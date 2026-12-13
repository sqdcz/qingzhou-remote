//! Key events for explicit taps on the playback toolbar.
//! Each value is a Windows virtual key. A negative value releases the key.

const CTRL: i32 = 0x11;
const SHIFT: i32 = 0x10;
const ALT: i32 = 0x12;
const META: i32 = 0x5B;

pub(crate) fn events(command: i32) -> Vec<i32> {
    let chord: &[i32] = match command {
        0 => &[CTRL, 0x43], // Copy
        1 => &[CTRL, 0x56], // Paste
        2 => &[CTRL, 0x58], // Cut
        3 => &[CTRL, 0x5A], // Undo
        4 => &[CTRL, 0x41], // Select all
        5 => &[ALT, 0x09], // Switch windows
        6 => &[META, 0x44], // Show desktop
        7 => &[META, 0x45], // File Explorer
        8 => &[CTRL, SHIFT, 0x1B], // Task Manager
        _ => return Vec::new(),
    };
    chord.iter().copied().chain(chord.iter().rev().map(|key| -*key)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_release_all_keys_in_reverse_order() {
        assert_eq!(events(0), [CTRL, 0x43, -0x43, -CTRL]);
        assert_eq!(events(5), [ALT, 0x09, -0x09, -ALT]);
        assert_eq!(events(8), [CTRL, SHIFT, 0x1B, -0x1B, -SHIFT, -CTRL]);
        for command in 0..=8 {
            let sequence = events(command);
            let (down, up) = sequence.split_at(sequence.len() / 2);
            assert!(down.iter().all(|key| *key > 0));
            assert!(down.iter().rev().copied().eq(up.iter().map(|key| -*key)));
        }
        assert!(events(-1).is_empty());
        assert!(events(9).is_empty());
    }
}
