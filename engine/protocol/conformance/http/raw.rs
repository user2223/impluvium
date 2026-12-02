// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

pub const INVALID_TIMESTAMP: &[u8] = &[0x12, 6, 0x10, 0x80, 0x94, 0xeb, 0xdc, 0x03];
pub const SPLIT_TIMESTAMP: &[u8] = &[0x12, 0, 0x12, 0];

pub fn mixed_platform_flood() -> Vec<u8> {
    let mut game = b"\x0a\x2400000000-0000-4000-8000-000000000001\x12\x04Game".to_vec();
    game.extend_from_slice(&[0x1a, 5, 1, 1, 1, 1, 1]);
    game.extend_from_slice(&[0x18, 1, 0x18, 1, 0x18, 1, 0x18, 1]);
    let mut response = vec![0x0a, u8::try_from(game.len()).unwrap()];
    response.extend_from_slice(&game);
    response
}

pub fn nested_json() -> Vec<u8> {
    format!(r#"{{"ignored":{}0{}}}"#, "[".repeat(64), "]".repeat(64)).into_bytes()
}

pub fn error_metadata(duplicate_key: bool) -> Vec<u8> {
    let mut info = Vec::new();
    // Keep duplicates below the independent 32-entry limit.
    let count = if duplicate_key { 2 } else { 33 };
    for index in 0..count {
        let key = if duplicate_key {
            "same".into()
        } else {
            format!("k{index}")
        };
        info.extend_from_slice(&[0x12, (key.len() + 9) as u8, 0x0a, key.len() as u8]);
        info.extend_from_slice(key.as_bytes());
        info.extend_from_slice(b"\x12\x05value");
    }
    let value = base64(&info);
    format!(
        r#"{{"code":"unauthenticated","details":[{{"type":"impluvium.v2.ErrorInfo","value":"{value}"}}]}}"#
    )
    .into_bytes()
}

pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for group in bytes.chunks(3) {
        let a = group[0];
        let b = group.get(1).copied().unwrap_or_default();
        let c = group.get(2).copied().unwrap_or_default();
        for (index, digit) in [
            a >> 2,
            (a << 4 | b >> 4) & 63,
            (b << 2 | c >> 6) & 63,
            c & 63,
        ]
        .into_iter()
        .enumerate()
        {
            text.push(if index <= group.len() {
                char::from(ALPHABET[usize::from(digit)])
            } else {
                '='
            });
        }
    }
    text
}
