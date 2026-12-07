//! Putting pins imported from Windows' own taskbar in Windows' order.
//!
//! Windows keeps one shortcut file per taskbar pin, but stores their order
//! separately, in an undocumented binary registry value. That value embeds
//! each shortcut's file name as UTF-16 text, in pin order (at any byte
//! offset, so even and odd positions are both searched). [`order_by_blob`]
//! sorts the shortcuts by where their name first appears. Names that don't
//! appear (or no value at all) go last, alphabetically, so the import still
//! works when the format changes.

use std::cmp::Ordering;

/// The order (indices into `file_names`) in which to pin the shortcuts.
///
/// `blob` is Windows' order value if it could be read. A name only counts as
/// found when the UTF-16 character right before it isn't printable text, so
/// `Git.lnk` is never found inside `SourceGit.lnk`.
///
/// # Examples
///
/// ```
/// use tessera_model::pin_import::order_by_blob;
/// let names = ["B.lnk".to_owned(), "A.lnk".to_owned()];
/// // No order information: alphabetical.
/// assert_eq!(order_by_blob(&names, None), [1, 0]);
/// ```
#[must_use]
pub fn order_by_blob(file_names: &[String], blob: Option<&[u8]>) -> Vec<usize> {
    let positions: Vec<Option<usize>> = file_names
        .iter()
        .map(|name| blob.and_then(|bytes| find_name(bytes, name)))
        .collect();
    let mut order: Vec<usize> = (0..file_names.len()).collect();
    order.sort_by(|&a, &b| match (positions[a], positions[b]) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => file_names[a]
            .to_lowercase()
            .cmp(&file_names[b].to_lowercase()),
    });
    order
}

/// Byte offset of the first standalone UTF-16LE occurrence of `name` in
/// `blob`, at any alignment.
fn find_name(blob: &[u8], name: &str) -> Option<usize> {
    let needle: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    if needle.is_empty() || needle.len() > blob.len() {
        return None;
    }
    (0..=blob.len() - needle.len())
        .find(|&start| blob[start..].starts_with(&needle) && !preceded_by_text(blob, start))
}

/// Whether the UTF-16LE unit just before `start` is printable ASCII text
/// (meaning the match is the tail of a longer name).
fn preceded_by_text(blob: &[u8], start: usize) -> bool {
    match start.checked_sub(2).and_then(|at| blob.get(at..start)) {
        Some(&[low, 0]) => low.is_ascii_graphic() || low == b' ',
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// UTF-16LE bytes of `text`.
    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    /// A blob with binary filler and each name at the given extra offset.
    fn blob(entries: &[(&str, usize)]) -> Vec<u8> {
        let mut bytes = vec![0x14, 0x00, 0x1F, 0x80];
        for (name, padding) in entries {
            bytes.extend(std::iter::repeat_n(0xEE, *padding));
            bytes.extend([0x00, 0x00]);
            bytes.extend(utf16(name));
            bytes.extend([0x00, 0x00, 0x3A, 0x00, 0x09, 0x04]);
        }
        bytes
    }

    #[test]
    fn without_order_information_shortcuts_are_alphabetical_ignoring_case() {
        let list = names(&["waterfox.lnk", "SourceGit.lnk", "Midgard Survivors.lnk"]);
        assert_eq!(order_by_blob(&list, None), [2, 1, 0]);
    }

    #[test]
    fn shortcuts_follow_the_order_of_their_names_in_the_blob() {
        let list = names(&["Midgard Survivors.lnk", "SourceGit.lnk", "Waterfox.lnk"]);
        let order = blob(&[
            ("Waterfox.lnk", 0),
            ("SourceGit.lnk", 0),
            ("Midgard Survivors.lnk", 0),
        ]);
        assert_eq!(order_by_blob(&list, Some(&order)), [2, 1, 0]);
    }

    #[test]
    fn names_at_odd_byte_offsets_are_found_too() {
        let list = names(&["A.lnk", "B.lnk"]);
        let order = blob(&[("B.lnk", 1), ("A.lnk", 3)]);
        assert_eq!(order_by_blob(&list, Some(&order)), [1, 0]);
    }

    #[test]
    fn names_missing_from_the_blob_go_last_alphabetically() {
        let list = names(&["Zed.lnk", "Known.lnk", "Alpha.lnk"]);
        let order = blob(&[("Known.lnk", 0)]);
        assert_eq!(order_by_blob(&list, Some(&order)), [1, 2, 0]);
    }

    #[test]
    fn a_name_is_not_found_inside_a_longer_name() {
        let list = names(&["Git.lnk", "SourceGit.lnk"]);
        // Only SourceGit is in the blob; Git must not match inside it.
        let order = blob(&[("SourceGit.lnk", 0)]);
        assert_eq!(order_by_blob(&list, Some(&order)), [1, 0]);
    }

    #[test]
    fn no_shortcuts_means_an_empty_order() {
        assert!(order_by_blob(&[], Some(&[1, 2, 3])).is_empty());
    }
}
