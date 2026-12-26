//! Front matter, title/filename helpers and the MD5 compatibility hash.

use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrontMatter {
    pub title: Option<String>,
    pub confluence_id: Option<String>,
    pub confluence_space: Option<String>,
    pub confluence_version: Option<u32>,
    pub confluence_content_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMarkdown<'a> {
    pub front: FrontMatter,
    pub body: &'a str,
}

/// Split an optional leading front-matter block from Markdown text.
#[must_use]
pub fn split_front_matter(text: &str) -> ParsedMarkdown<'_> {
    let Some((inner_start, inner_end, after_start)) = head_bounds(text) else {
        return ParsedMarkdown {
            front: FrontMatter::default(),
            body: text,
        };
    };
    let front = parse_fields(&text[inner_start..inner_end]);
    let after = &text[after_start..];
    let body = skip_leading_blank_lines(after);
    ParsedMarkdown { front, body }
}

/// Return the Markdown body without the front-matter block.
#[must_use]
pub fn body_after_front_matter(text: &str) -> &str {
    split_front_matter(text).body
}

fn skip_leading_blank_lines(text: &str) -> &str {
    let mut offset = 0;
    for (index, character) in text.char_indices() {
        if character.is_whitespace() {
            offset = index + character.len_utf8();
        } else {
            break;
        }
    }
    &text[offset..]
}

fn looks_like_field_line(line: &str) -> bool {
    let Some((key, _)) = line.split_once(':') else {
        return false;
    };
    let key = key.trim();
    let mut characters = key.chars();
    characters
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic() || character == '_')
        && characters.all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        })
}

/// Offsets of the head: inner start, inner end (before closing line), body start.
fn head_bounds(text: &str) -> Option<(usize, usize, usize)> {
    let first_end = text.find('\n')?;
    if text[..first_end].trim_end() != "---" {
        return None;
    }
    let inner_start = first_end + 1;
    let mut line_start = inner_start;
    let mut first_nonempty: Option<&str> = None;
    while line_start <= text.len() {
        let line_end = text[line_start..]
            .find('\n')
            .map_or(text.len(), |offset| line_start + offset);
        let line = text[line_start..line_end].trim_end_matches('\r');
        if line == "---" {
            let first = first_nonempty?;
            if !looks_like_field_line(first) {
                return None;
            }
            let after_start = if line_end < text.len() {
                line_end + 1
            } else {
                text.len()
            };
            return Some((inner_start, line_start, after_start));
        }
        if first_nonempty.is_none() && !line.trim().is_empty() {
            first_nonempty = Some(line);
        }
        if line_end >= text.len() {
            break;
        }
        line_start = line_end + 1;
    }
    None
}

fn parse_fields(inner: &str) -> FrontMatter {
    let mut front = FrontMatter::default();
    for line in inner.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key.eq_ignore_ascii_case("title") {
            if front.title.is_none() {
                front.title = Some(unquote(value));
            }
        } else if key.eq_ignore_ascii_case("confluence_id") {
            front.confluence_id = Some(unquote(value));
        } else if key.eq_ignore_ascii_case("confluence_space") {
            front.confluence_space = Some(unquote(value));
        } else if key.eq_ignore_ascii_case("confluence_version") {
            front.confluence_version = value.parse().ok();
        } else if key.eq_ignore_ascii_case("confluence_content_hash") {
            front.confluence_content_hash = Some(unquote(value));
        }
    }
    front
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        let inner = &value[1..value.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut characters = inner.chars();
        while let Some(character) = characters.next() {
            if character == '\\' {
                match characters.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(character);
            }
        }
        out
    } else {
        value.to_owned()
    }
}

/// Title comparison key matching the case and separator normalisation used
/// when looking pages up by title.
#[must_use]
pub fn normalize_title(title: &str) -> String {
    let mut out = String::new();
    let mut separator = false;
    for character in title.trim().chars().flat_map(char::to_lowercase) {
        if character == '-' || character == '_' || character.is_whitespace() {
            if !separator {
                out.push('-');
                separator = true;
            }
        } else {
            out.push(character);
            separator = false;
        }
    }
    out
}

/// Extract the page title from front matter, else the first H1 in the text.
#[must_use]
pub fn extract_title(markdown: &str) -> Option<String> {
    let parsed = split_front_matter(markdown);
    if let Some(title) = parsed.front.title.filter(|title| !title.is_empty()) {
        return Some(title);
    }
    for line in parsed.body.lines() {
        if let Some(rest) = line.strip_prefix('#')
            && rest.starts_with(char::is_whitespace)
        {
            let title = rest.trim();
            if !title.is_empty() {
                return Some(title.to_owned());
            }
        }
    }
    None
}

/// Derive a human title from a file or directory path.
#[must_use]
pub fn filename_to_title(path: &Path) -> String {
    let name = path
        .file_stem()
        .or_else(|| path.file_name())
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();
    let spaced = name.replace(['_', '-'], " ");
    spaced
        .split_whitespace()
        .map(|word| {
            let mut characters = word.chars();
            match characters.next() {
                Some(first) => {
                    first.to_uppercase().collect::<String>() + &characters.as_str().to_lowercase()
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Convert a page title to the stable filename used by pull; an empty slug
/// uses the page number.
#[must_use]
pub fn title_to_filename(title: &str, page_id: &str) -> String {
    let mut slug: String = title
        .trim()
        .to_lowercase()
        .chars()
        .filter(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || character.is_whitespace()
                || *character == '-'
                || *character == '_'
        })
        .map(|character| {
            if character.is_whitespace() || character == '_' {
                '-'
            } else {
                character
            }
        })
        .collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let slug = slug.trim_matches('-').to_owned();
    if slug.is_empty() {
        page_id.to_owned()
    } else {
        slug
    }
}

fn quote_value(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Stamp the four sync fields in the head, keeping every other head line and
/// every byte of the text after the head.
#[must_use]
pub fn stamp_head(
    text: &str,
    page_id: &str,
    space_key: &str,
    version: u32,
    content_hash: &str,
) -> String {
    let fields = [
        ("confluence_id", format!("\"{}\"", quote_value(page_id))),
        (
            "confluence_space",
            format!("\"{}\"", quote_value(space_key)),
        ),
        ("confluence_version", version.to_string()),
        (
            "confluence_content_hash",
            format!("\"{}\"", quote_value(content_hash)),
        ),
    ];
    if let Some((inner_start, inner_end, _)) = head_bounds(text) {
        let inner = &text[inner_start..inner_end];
        let mut kept = String::new();
        let mut written = [false; 4];
        for line in inner.split_inclusive('\n') {
            let raw = line.trim_end_matches('\n').trim_end_matches('\r');
            let ending = if line.ends_with("\r\n") { "\r\n" } else { "\n" };
            let key = raw
                .split_once(':')
                .map(|(key, _)| key.trim().to_ascii_lowercase());
            let mut replaced = false;
            if let Some(key) = key {
                for (index, (name, value)) in fields.iter().enumerate() {
                    if key == *name {
                        kept.push_str(&format!("{name}: {value}{ending}"));
                        written[index] = true;
                        replaced = true;
                        break;
                    }
                }
            }
            if !replaced {
                kept.push_str(line);
            }
        }
        for (index, (name, value)) in fields.iter().enumerate() {
            if !written[index] {
                kept.push_str(&format!("{name}: {value}\n"));
            }
        }
        format!("{}{}{}", &text[..inner_start], kept, &text[inner_end..])
    } else {
        let mut out = String::from("---\n");
        for (name, value) in fields {
            out.push_str(&format!("{name}: {value}\n"));
        }
        out.push_str("---\n\n");
        out.push_str(text);
        out
    }
}

/// The compatibility content hash used in pulled front matter.
#[must_use]
pub fn md5_hex(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut state = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    let mut data = bytes.to_vec();
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bit_len.to_le_bytes());
    const SHIFT: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76a_a478,
        0xe8c7_b756,
        0x2420_70db,
        0xc1bd_ceee,
        0xf57c_0faf,
        0x4787_c62a,
        0xa830_4613,
        0xfd46_9501,
        0x6980_98d8,
        0x8b44_f7af,
        0xffff_5bb1,
        0x895c_d7be,
        0x6b90_1122,
        0xfd98_7193,
        0xa679_438e,
        0x49b4_0821,
        0xf61e_2562,
        0xc040_b340,
        0x265e_5a51,
        0xe9b6_c7aa,
        0xd62f_105d,
        0x0244_1453,
        0xd8a1_e681,
        0xe7d3_fbc8,
        0x21e1_cde6,
        0xc337_07d6,
        0xf4d5_0d87,
        0x455a_14ed,
        0xa9e3_e905,
        0xfcef_a3f8,
        0x676f_02d9,
        0x8d2a_4c8a,
        0xfffa_3942,
        0x8771_f681,
        0x6d9d_6122,
        0xfde5_380c,
        0xa4be_ea44,
        0x4bde_cfa9,
        0xf6bb_4b60,
        0xbebf_bc70,
        0x289b_7ec6,
        0xeaa1_27fa,
        0xd4ef_3085,
        0x0488_1d05,
        0xd9d4_d039,
        0xe6db_99e5,
        0x1fa2_7cf8,
        0xc4ac_5665,
        0xf429_2244,
        0x432a_ff97,
        0xab94_23a7,
        0xfc93_a039,
        0x655b_59c3,
        0x8f0c_cc92,
        0xffef_f47d,
        0x8584_5dd1,
        0x6fa8_7e4f,
        0xfe2c_e6e0,
        0xa301_4314,
        0x4e08_11a1,
        0xf753_7e82,
        0xbd3a_f235,
        0x2ad7_d2bb,
        0xeb86_d391,
    ];
    for chunk in data.chunks_exact(64) {
        let mut words = [0u32; 16];
        for (index, word) in chunk.chunks_exact(4).enumerate() {
            words[index] = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
        }
        let (mut a, mut b, mut c, mut d) = (state[0], state[1], state[2], state[3]);
        for index in 0..64 {
            let (f, g) = match index {
                0..=15 => ((b & c) | (!b & d), index),
                16..=31 => ((d & b) | (!d & c), (5 * index + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * index + 5) % 16),
                _ => (c ^ (b | !d), (7 * index) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a
                .wrapping_add(f)
                .wrapping_add(K[index])
                .wrapping_add(words[g]);
            b = b.wrapping_add(sum.rotate_left(SHIFT[index]));
            a = temp;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }
    state
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
