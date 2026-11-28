//! The up-case table every exFAT volume carries, used to compare file
//! names without regard to case.

/// Marks a run of characters that map to themselves in the stored form.
const IDENTITY_RUN: u16 = 0xFFFF;

/// The upper-case form of a UTF-16 code unit, or the unit itself when it
/// has no single-unit upper case.
fn simple_uppercase(unit: u16) -> u16 {
    let Some(character) = char::from_u32(u32::from(unit)) else {
        return unit;
    };
    let mut upper = character.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(single), None) => u16::try_from(u32::from(single)).unwrap_or(unit),
        _ => unit,
    }
}

/// Builds the table in its stored, compressed form: one entry per UTF-16
/// code unit, with runs of unchanged characters collapsed.
pub fn build_compressed() -> Vec<u8> {
    let mut entries: Vec<u16> = Vec::new();
    let mut unit = 0u32;
    while unit <= 0xFFFF {
        let mut run = 0u32;
        while unit + run <= 0xFFFF && simple_uppercase((unit + run) as u16) == (unit + run) as u16 {
            run += 1;
        }
        if run >= 2 {
            entries.push(IDENTITY_RUN);
            entries.push(run as u16);
            unit += run;
        } else {
            entries.push(simple_uppercase(unit as u16));
            unit += 1;
        }
    }
    entries
        .iter()
        .flat_map(|entry| entry.to_le_bytes())
        .collect()
}

/// Expands a stored table into one entry per code unit. Characters past
/// the end of a short table map to themselves.
pub fn expand(stored: &[u8]) -> Vec<u16> {
    let mut table: Vec<u16> = Vec::with_capacity(0x1_0000);
    let mut entries = stored
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
    while table.len() < 0x1_0000 {
        match entries.next() {
            Some(IDENTITY_RUN) => {
                let run = usize::from(entries.next().unwrap_or(0));
                for _ in 0..run.min(0x1_0000 - table.len()) {
                    table.push(table.len() as u16);
                }
            }
            Some(upper) => table.push(upper),
            None => table.push(table.len() as u16),
        }
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_table_expands_to_the_expected_mappings() {
        let stored = build_compressed();
        assert!(
            stored.len() < 16 * 1024,
            "compression keeps the table small"
        );

        let table = expand(&stored);
        assert_eq!(table.len(), 0x1_0000);
        assert_eq!(table[usize::from(b'a')], u16::from(b'A'));
        assert_eq!(table[usize::from(b'Z')], u16::from(b'Z'));
        assert_eq!(table[usize::from(b'7')], u16::from(b'7'));
        assert_eq!(table[0x00E9], 0x00C9, "é maps to É");
        assert_eq!(table[0x00DF], 0x00DF, "ß has no single-unit upper case");
        assert_eq!(table[0x4E2D], 0x4E2D, "CJK maps to itself");
    }

    #[test]
    fn a_table_covering_only_ascii_still_expands_fully() {
        let ascii: Vec<u8> = (0u16..128)
            .map(|unit| {
                if (97..=122).contains(&unit) {
                    unit - 32
                } else {
                    unit
                }
            })
            .flat_map(u16::to_le_bytes)
            .collect();
        let table = expand(&ascii);
        assert_eq!(table[usize::from(b'q')], u16::from(b'Q'));
        assert_eq!(table[0x00E9], 0x00E9);
    }
}
