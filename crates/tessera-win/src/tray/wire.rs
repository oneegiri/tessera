//! Decoding the tray requests apps send with `Shell_NotifyIcon`.
//!
//! `Shell_NotifyIcon` (in `shell32.dll`, inside the app's process) packs the
//! app's `NOTIFYICONDATA` into a fixed message and sends it with
//! `WM_COPYDATA` to the window of class `Shell_TrayWnd`. The layout is not
//! documented by Microsoft, but has been stable since Windows 7 and is the
//! one alternative shells (ManagedShell, Cairo Desktop, RetroBar) read:
//!
//! ```text
//! offset  size  field
//!      0     4  signature (0x34753423)
//!      4     4  command (NIM_ADD = 0 … NIM_SETVERSION = 4)
//!      8   956  NOTIFYICONDATAW in its 32-bit layout:
//!                 +0 cbSize, +4 hWnd (32 bits), +8 uID, +12 uFlags,
//!                 +16 uCallbackMessage, +20 hIcon (32 bits),
//!                 +24 szTip[128], +280 dwState, +284 dwStateMask,
//!                 +288 szInfo[256], +800 uTimeoutOrVersion,
//!                 +804 szInfoTitle[64], +932 dwInfoFlags,
//!                 +936 guidItem, +952 hBalloonIcon
//! ```
//!
//! Window and icon handles travel as 32 bits even for 64-bit apps: Windows
//! guarantees their upper half is a sign extension, so they are widened
//! back with the sign. Fields beyond what an older app sent are read as
//! zero. Decoding works on a plain byte slice, so it is safe code and unit
//! tested.
//!
//! `Shell_NotifyIconGetRect` (an app asking where its icon is, to place its
//! own pop-up) arrives the same way with `dwData` 3, once per corner:
//!
//! ```text
//! offset  size  field
//!      0     4  signature (0x34753423)
//!      4     4  corner (1 = top-left, 2 = bottom-right)
//!      8     4  size, then 4 bytes of padding
//!     16     4  hWnd (32 bits)
//!     20     4  uID
//!     24    16  guidItem (all zeros: not used)
//! ```

use tessera_model::tray::{Balloon, IconFields, RectCorner, TrayCommand, TrayMessage};

/// First field of every tray request.
const SIGNATURE: u32 = 0x3475_3423;

/// Where `NOTIFYICONDATAW` starts in the message.
const DATA: usize = 8;
/// Offsets inside `NOTIFYICONDATAW` (32-bit layout).
const WINDOW: usize = DATA + 4;
/// See [`WINDOW`].
const ID: usize = DATA + 8;
/// See [`WINDOW`].
const FLAGS: usize = DATA + 12;
/// See [`WINDOW`].
const CALLBACK: usize = DATA + 16;
/// See [`WINDOW`].
const ICON: usize = DATA + 20;
/// See [`WINDOW`].
const TIP: usize = DATA + 24;
/// See [`WINDOW`].
const STATE: usize = DATA + 280;
/// See [`WINDOW`].
const STATE_MASK: usize = DATA + 284;
/// See [`WINDOW`].
const INFO: usize = DATA + 288;
/// See [`WINDOW`].
const VERSION: usize = DATA + 800;
/// See [`WINDOW`].
const INFO_TITLE: usize = DATA + 804;
/// See [`WINDOW`].
const GUID: usize = DATA + 936;

/// Text field lengths, in UTF-16 units.
const TIP_UNITS: usize = 128;
/// See [`TIP_UNITS`].
const INFO_UNITS: usize = 256;
/// See [`TIP_UNITS`].
const INFO_TITLE_UNITS: usize = 64;

/// `uFlags` bits: which fields are valid.
const NIF_MESSAGE: u32 = 0x01;
/// See [`NIF_MESSAGE`].
const NIF_ICON: u32 = 0x02;
/// See [`NIF_MESSAGE`].
const NIF_TIP: u32 = 0x04;
/// See [`NIF_MESSAGE`].
const NIF_STATE: u32 = 0x08;
/// See [`NIF_MESSAGE`].
const NIF_INFO: u32 = 0x10;
/// See [`NIF_MESSAGE`].
const NIF_GUID: u32 = 0x20;
/// See [`NIF_MESSAGE`].
const NIF_SHOWTIP: u32 = 0x80;
/// `dwState` bit: the icon is hidden.
const NIS_HIDDEN: u32 = 0x01;

/// Why a message couldn't be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum WireError {
    /// Too short to hold even the icon's identity.
    #[error("tray message too short ({0} bytes)")]
    TooShort(usize),
    /// The first field isn't the tray request signature.
    #[error("unexpected tray message signature {0:#x}")]
    Signature(u32),
    /// The command number isn't one of `NIM_ADD` … `NIM_SETVERSION`.
    #[error("unknown tray command {0}")]
    Command(u32),
}

/// Decodes one tray request.
///
/// # Errors
///
/// Returns [`WireError`] if the bytes aren't a tray request.
pub(crate) fn decode(bytes: &[u8]) -> Result<TrayMessage, WireError> {
    // Window, number and flags are the minimum any app sends.
    if bytes.len() < FLAGS + 4 {
        return Err(WireError::TooShort(bytes.len()));
    }
    let signature = u32_at(bytes, 0);
    if signature != SIGNATURE {
        return Err(WireError::Signature(signature));
    }
    let command = match u32_at(bytes, 4) {
        0 => TrayCommand::Add,
        1 => TrayCommand::Modify,
        2 => TrayCommand::Delete,
        3 => TrayCommand::SetFocus,
        4 => TrayCommand::SetVersion,
        other => return Err(WireError::Command(other)),
    };
    let flags = u32_at(bytes, FLAGS);
    let has = |flag: u32| flags & flag != 0;
    let state_mask = u32_at(bytes, STATE_MASK);
    let fields = IconFields {
        window: handle_at(bytes, WINDOW),
        id: u32_at(bytes, ID),
        guid: has(NIF_GUID).then(|| guid_at(bytes, GUID)).flatten(),
        callback_message: has(NIF_MESSAGE).then(|| u32_at(bytes, CALLBACK)),
        icon: has(NIF_ICON).then(|| handle_at(bytes, ICON)),
        tip: has(NIF_TIP).then(|| text_at(bytes, TIP, TIP_UNITS)),
        hidden: (has(NIF_STATE) && state_mask & NIS_HIDDEN != 0)
            .then(|| u32_at(bytes, STATE) & NIS_HIDDEN != 0),
        balloon: has(NIF_INFO).then(|| Balloon {
            title: text_at(bytes, INFO_TITLE, INFO_TITLE_UNITS),
            text: text_at(bytes, INFO, INFO_UNITS),
        }),
        version: u32_at(bytes, VERSION),
        show_tip: has(NIF_SHOWTIP),
    };
    Ok(TrayMessage { command, fields })
}

/// An app asking where its icon is (`Shell_NotifyIconGetRect`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IconQuery {
    /// Which corner of the rectangle this message asks for.
    pub corner: RectCorner,
    /// The icon's window.
    pub window: isize,
    /// The icon's number.
    pub id: u32,
    /// The icon's GUID; `None` when the app left it all zeros.
    pub guid: Option<u128>,
}

/// Offsets in the `Shell_NotifyIconGetRect` message (`dwData` 3):
/// signature, corner (1 top-left, 2 bottom-right), size, padding, window
/// (32 bits), number, GUID.
const QUERY_CORNER: usize = 4;
/// See [`QUERY_CORNER`].
const QUERY_WINDOW: usize = 16;
/// See [`QUERY_CORNER`].
const QUERY_ID: usize = 20;
/// See [`QUERY_CORNER`].
const QUERY_GUID: usize = 24;
/// Full size of the message.
const QUERY_SIZE: usize = QUERY_GUID + 16;

/// Decodes one icon position question.
///
/// # Errors
///
/// Returns [`WireError`] if the bytes aren't such a question.
pub(crate) fn decode_icon_query(bytes: &[u8]) -> Result<IconQuery, WireError> {
    if bytes.len() < QUERY_SIZE {
        return Err(WireError::TooShort(bytes.len()));
    }
    let signature = u32_at(bytes, 0);
    if signature != SIGNATURE {
        return Err(WireError::Signature(signature));
    }
    let corner = match u32_at(bytes, QUERY_CORNER) {
        1 => RectCorner::TopLeft,
        2 => RectCorner::BottomRight,
        other => return Err(WireError::Command(other)),
    };
    Ok(IconQuery {
        corner,
        window: handle_at(bytes, QUERY_WINDOW),
        id: u32_at(bytes, QUERY_ID),
        guid: guid_at(bytes, QUERY_GUID).filter(|&guid| guid != 0),
    })
}

/// The little-endian `u32` at `offset`; 0 past the end of the message.
fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    bytes
        .get(offset..offset + 4)
        .and_then(|slice| slice.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

/// A 32-bit handle at `offset`, widened with its sign as Windows requires.
fn handle_at(bytes: &[u8], offset: usize) -> isize {
    #[expect(
        clippy::cast_possible_wrap,
        reason = "reinterpreting the bits as signed is the point: handles are sign-extended"
    )]
    let signed = u32_at(bytes, offset) as i32;
    isize::try_from(signed).unwrap_or(0)
}

/// The 16-byte GUID at `offset`, as one opaque number; `None` if the
/// message ends before it.
fn guid_at(bytes: &[u8], offset: usize) -> Option<u128> {
    bytes
        .get(offset..offset + 16)
        .and_then(|slice| slice.try_into().ok())
        .map(u128::from_le_bytes)
}

/// The NUL-terminated UTF-16 text in the `units`-long field at `offset`.
/// Text missing from a short message is empty; invalid UTF-16 is replaced.
fn text_at(bytes: &[u8], offset: usize, units: usize) -> String {
    let end = (offset + units * 2).min(bytes.len());
    let Some(field) = bytes.get(offset..end) else {
        return String::new();
    };
    let text: Vec<u16> = field
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|&unit| unit != 0)
        .collect();
    String::from_utf16_lossy(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Size of the whole message as current Windows versions send it.
    const MESSAGE_SIZE: usize = DATA + 956;

    /// A full-size message with the signature and `command`.
    fn message(command: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; MESSAGE_SIZE];
        put_u32(&mut bytes, 0, SIGNATURE);
        put_u32(&mut bytes, 4, command);
        put_u32(&mut bytes, DATA, 956);
        bytes
    }

    fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_text(bytes: &mut [u8], offset: usize, text: &str) {
        for (index, unit) in text.encode_utf16().enumerate() {
            bytes[offset + index * 2..offset + index * 2 + 2].copy_from_slice(&unit.to_le_bytes());
        }
    }

    #[test]
    fn an_add_request_is_decoded_with_every_flagged_field() {
        let mut bytes = message(0);
        put_u32(&mut bytes, WINDOW, 0x0001_0ABC);
        put_u32(&mut bytes, ID, 7);
        put_u32(
            &mut bytes,
            FLAGS,
            NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_STATE | NIF_SHOWTIP,
        );
        put_u32(&mut bytes, CALLBACK, 0x8001);
        put_u32(&mut bytes, ICON, 0x0002_0123);
        put_text(&mut bytes, TIP, "Volume: 40%");
        put_u32(&mut bytes, STATE, NIS_HIDDEN);
        put_u32(&mut bytes, STATE_MASK, NIS_HIDDEN);

        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.command, TrayCommand::Add);
        let fields = decoded.fields;
        assert_eq!(fields.window, 0x0001_0ABC);
        assert_eq!(fields.id, 7);
        assert_eq!(fields.callback_message, Some(0x8001));
        assert_eq!(fields.icon, Some(0x0002_0123));
        assert_eq!(fields.tip.as_deref(), Some("Volume: 40%"));
        assert_eq!(fields.hidden, Some(true));
        assert!(fields.show_tip);
        assert_eq!(fields.guid, None);
        assert_eq!(fields.balloon, None);
    }

    #[test]
    fn fields_without_their_flag_are_left_out() {
        let mut bytes = message(1);
        put_u32(&mut bytes, CALLBACK, 0x8001);
        put_text(&mut bytes, TIP, "ignored");
        let fields = decode(&bytes).unwrap().fields;
        assert_eq!(fields.callback_message, None);
        assert_eq!(fields.icon, None);
        assert_eq!(fields.tip, None);
        assert_eq!(fields.hidden, None);
    }

    #[test]
    fn state_changes_only_count_for_bits_in_the_mask() {
        let mut bytes = message(1);
        put_u32(&mut bytes, FLAGS, NIF_STATE);
        put_u32(&mut bytes, STATE, NIS_HIDDEN);
        // Hidden bit set but not in the mask: the app isn't changing it.
        assert_eq!(decode(&bytes).unwrap().fields.hidden, None);
        put_u32(&mut bytes, STATE, 0);
        put_u32(&mut bytes, STATE_MASK, NIS_HIDDEN);
        assert_eq!(decode(&bytes).unwrap().fields.hidden, Some(false));
    }

    #[test]
    fn handles_are_widened_with_their_sign() {
        let mut bytes = message(0);
        put_u32(&mut bytes, WINDOW, 0xFFFF_FFF0);
        assert_eq!(decode(&bytes).unwrap().fields.window, -16);
    }

    #[test]
    fn balloons_guids_and_versions_are_decoded() {
        let mut bytes = message(4);
        put_u32(&mut bytes, FLAGS, NIF_INFO | NIF_GUID);
        put_text(&mut bytes, INFO, "Backup finished");
        put_text(&mut bytes, INFO_TITLE, "Backup");
        put_u32(&mut bytes, VERSION, 4);
        bytes[GUID..GUID + 16].copy_from_slice(&[1; 16]);
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.command, TrayCommand::SetVersion);
        assert_eq!(decoded.fields.version, 4);
        assert_eq!(decoded.fields.guid, Some(u128::from_le_bytes([1; 16])));
        let balloon = decoded.fields.balloon.unwrap();
        assert_eq!(balloon.title, "Backup");
        assert_eq!(balloon.text, "Backup finished");
    }

    #[test]
    fn a_tooltip_filling_its_whole_field_is_kept_without_overflowing() {
        let mut bytes = message(0);
        put_u32(&mut bytes, FLAGS, NIF_TIP);
        let long = "x".repeat(TIP_UNITS);
        put_text(&mut bytes, TIP, &long);
        assert_eq!(decode(&bytes).unwrap().fields.tip, Some(long));
    }

    #[test]
    fn short_messages_read_missing_fields_as_empty() {
        let mut bytes = message(0);
        put_u32(&mut bytes, FLAGS, NIF_TIP | NIF_ICON | NIF_GUID);
        put_text(&mut bytes, TIP, "Old app");
        bytes.truncate(TIP + 20);
        let fields = decode(&bytes).unwrap().fields;
        assert_eq!(fields.tip.as_deref(), Some("Old app"));
        assert_eq!(fields.guid, None);
    }

    /// An icon position question for `corner` (1 or 2).
    fn query(corner: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; QUERY_SIZE];
        put_u32(&mut bytes, 0, SIGNATURE);
        put_u32(&mut bytes, QUERY_CORNER, corner);
        put_u32(&mut bytes, 8, 40);
        bytes
    }

    #[test]
    fn icon_position_questions_are_decoded() {
        let mut bytes = query(2);
        put_u32(&mut bytes, QUERY_WINDOW, 0xFFFF_FFF0);
        put_u32(&mut bytes, QUERY_ID, 100);
        let decoded = decode_icon_query(&bytes).unwrap();
        assert_eq!(
            decoded,
            IconQuery {
                corner: RectCorner::BottomRight,
                window: -16,
                id: 100,
                guid: None,
            }
        );
        bytes[QUERY_GUID..QUERY_GUID + 16].copy_from_slice(&[3; 16]);
        put_u32(&mut bytes, QUERY_CORNER, 1);
        let decoded = decode_icon_query(&bytes).unwrap();
        assert_eq!(decoded.corner, RectCorner::TopLeft);
        assert_eq!(decoded.guid, Some(u128::from_le_bytes([3; 16])));
    }

    #[test]
    fn damaged_icon_position_questions_are_rejected() {
        assert_eq!(decode_icon_query(&[0; 12]), Err(WireError::TooShort(12)));
        let mut bytes = query(1);
        put_u32(&mut bytes, 0, 0x1234);
        assert_eq!(decode_icon_query(&bytes), Err(WireError::Signature(0x1234)));
        assert_eq!(decode_icon_query(&query(5)), Err(WireError::Command(5)));
    }

    #[test]
    fn foreign_or_damaged_messages_are_rejected() {
        assert_eq!(decode(&[0; 10]), Err(WireError::TooShort(10)));
        let mut bytes = message(0);
        put_u32(&mut bytes, 0, 0x1234);
        assert_eq!(decode(&bytes), Err(WireError::Signature(0x1234)));
        assert_eq!(decode(&message(9)), Err(WireError::Command(9)));
    }
}
