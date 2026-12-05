//! Text on the PC disc is in DOS code page 850 (the French and Spanish briefings and menus use its accents).
//! The menu strings (`LANGUAGE/*.BIN`) are NUL-separated.

const CP850_HIGH: [char; 128] = [
    'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', //
    'É', 'æ', 'Æ', 'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', 'ø', '£', 'Ø', '×', 'ƒ', //
    'á', 'í', 'ó', 'ú', 'ñ', 'Ñ', 'ª', 'º', '¿', '®', '¬', '½', '¼', '¡', '«', '»', //
    '░', '▒', '▓', '│', '┤', 'Á', 'Â', 'À', '©', '╣', '║', '╗', '╝', '¢', '¥', '┐', //
    '└', '┴', '┬', '├', '─', '┼', 'ã', 'Ã', '╚', '╔', '╩', '╦', '╠', '═', '╬', '¤', //
    'ð', 'Ð', 'Ê', 'Ë', 'È', 'ı', 'Í', 'Î', 'Ï', '┘', '┌', '█', '▄', '¦', 'Ì', '▀', //
    'Ó', 'ß', 'Ô', 'Ò', 'õ', 'Õ', 'µ', 'þ', 'Þ', 'Ú', 'Û', 'Ù', 'ý', 'Ý', '¯', '´', //
    '\u{ad}', '±', '‗', '¾', '¶', '§', '÷', '¸', '°', '¨', '·', '¹', '³', '²', '■', '\u{a0}',
];

pub fn decode_cp850(data: &[u8]) -> String {
    data.iter()
        .map(|&b| {
            if b < 128 {
                b as char
            } else {
                CP850_HIGH[b as usize - 128]
            }
        })
        .collect()
}

/// NUL-separated strings, the last one's terminator optional.
pub fn parse_string_table(data: &[u8]) -> Vec<String> {
    let mut strings: Vec<String> = data.split(|&b| b == 0).map(decode_cp850).collect();
    if strings.last().is_some_and(String::is_empty) {
        strings.pop();
    }
    strings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_accents() {
        assert_eq!(decode_cp850(b"Entr\x82e \xa4 \xe0"), "Entrée ñ Ó");
    }

    #[test]
    fn splits_strings() {
        assert_eq!(parse_string_table(b"ONE\0TWO\0"), vec!["ONE", "TWO"]);
        assert_eq!(
            parse_string_table(b"ONE\0\0THREE"),
            vec!["ONE", "", "THREE"]
        );
    }
}
