//! The settings a structured file holds, apart from its comments and layout.
//!
//! A LaunchAgent written by hand and the one its template renders are often the same
//! plist: same keys, same values, other comments and indentation. Compared as text they
//! differ everywhere, so the commit stopped for nothing and sessions learned to run it
//! again without reading. Read as settings, they are equal, or the few that differ can
//! be named in one line.

use std::collections::BTreeMap;
use std::path::Path;

/// Each setting by its full path (`EnvironmentVariables.PATH`, `WatchPaths[0]`) with its
/// value written out. Two files hold the same settings exactly when their maps are equal,
/// so both sides keep apart what could be confused: text is quoted (`"30"` is not `30`),
/// and so is a key that holds anything but letters, digits, `_` and `-`.
pub(crate) type Settings = BTreeMap<String, String>;

/// Read a file's settings. `None` when its name is not a plist, TOML or JSON file, or when
/// it does not parse as one: then only its text can be compared.
pub(crate) fn read(rel: &str, bytes: &[u8]) -> Option<Settings> {
    let name = rel.strip_suffix(".disabled").unwrap_or(rel);
    let bytes = without_nit_header(bytes);
    let mut out = Settings::new();
    match Path::new(name).extension()?.to_str()? {
        "plist" => {
            let value = plist::Value::from_reader(std::io::Cursor::new(bytes)).ok()?;
            from_plist("", &value, &mut out);
        }
        "toml" => {
            let table: toml::Table = std::str::from_utf8(bytes).ok()?.parse().ok()?;
            from_toml("", &toml::Value::Table(table), &mut out);
        }
        "json" => from_json("", &serde_json::from_slice(bytes).ok()?, &mut out),
        _ => return None,
    }
    Some(out)
}

/// nit puts its own comment on the first line, before a plist's `<?xml …?>`, where XML
/// allows nothing (and as a `#` line in a `.plist.disabled`).
fn without_nit_header(bytes: &[u8]) -> &[u8] {
    if bytes.starts_with(b"<!-- Managed by nit") || bytes.starts_with(b"# Managed by nit") {
        let end = bytes.iter().position(|b| *b == b'\n');
        return end.map_or(&[], |i| &bytes[i + 1..]);
    }
    bytes
}

fn key(path: &str, name: &str) -> String {
    let plain = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let name = if plain {
        name.to_string()
    } else {
        format!("{name:?}")
    };
    if path.is_empty() {
        name
    } else {
        format!("{path}.{name}")
    }
}

/// A group's members, or the group itself when it is empty (an empty list is a setting).
fn group<T>(
    path: &str,
    empty: &str,
    members: impl Iterator<Item = (String, T)>,
    out: &mut Settings,
    mut each: impl FnMut(&str, T, &mut Settings),
) {
    let mut any = false;
    for (path, value) in members {
        any = true;
        each(&path, value, out);
    }
    if !any {
        out.insert(path.to_string(), empty.to_string());
    }
}

fn from_plist(path: &str, value: &plist::Value, out: &mut Settings) {
    use plist::Value;
    let leaf = match value {
        Value::Dictionary(d) => {
            let members = d.iter().map(|(k, v)| (key(path, k), v));
            return group(path, "{}", members, out, from_plist);
        }
        Value::Array(a) => {
            let members = a
                .iter()
                .enumerate()
                .map(|(i, v)| (format!("{path}[{i}]"), v));
            return group(path, "[]", members, out, from_plist);
        }
        Value::String(s) => format!("{s:?}"),
        Value::Boolean(b) => b.to_string(),
        Value::Integer(i) => i.to_string(),
        Value::Real(r) => format!("{r:?}"),
        Value::Date(d) => format!("date {}", d.to_xml_format()),
        Value::Data(d) => format!("data {}", hex::encode(d)),
        other => format!("{other:?}"),
    };
    out.insert(path.to_string(), leaf);
}

fn from_toml(path: &str, value: &toml::Value, out: &mut Settings) {
    use toml::Value;
    let leaf = match value {
        Value::Table(t) => {
            let members = t.iter().map(|(k, v)| (key(path, k), v));
            return group(path, "{}", members, out, from_toml);
        }
        Value::Array(a) => {
            let members = a
                .iter()
                .enumerate()
                .map(|(i, v)| (format!("{path}[{i}]"), v));
            return group(path, "[]", members, out, from_toml);
        }
        Value::String(s) => format!("{s:?}"),
        Value::Boolean(b) => b.to_string(),
        Value::Integer(i) => i.to_string(),
        Value::Float(f) => format!("{f:?}"),
        Value::Datetime(d) => format!("date {d}"),
    };
    out.insert(path.to_string(), leaf);
}

fn from_json(path: &str, value: &serde_json::Value, out: &mut Settings) {
    use serde_json::Value;
    let leaf = match value {
        Value::Object(o) => {
            let members = o.iter().map(|(k, v)| (key(path, k), v));
            return group(path, "{}", members, out, from_json);
        }
        Value::Array(a) => {
            let members = a
                .iter()
                .enumerate()
                .map(|(i, v)| (format!("{path}[{i}]"), v));
            return group(path, "[]", members, out, from_json);
        }
        Value::String(s) => format!("{s:?}"),
        other => other.to_string(),
    };
    out.insert(path.to_string(), leaf);
}

#[cfg(test)]
mod tests {
    use super::*;

    const HAND: &str = include_str!("../tests/fixtures/agent_by_hand.plist");
    const RENDERED: &str = include_str!("../tests/fixtures/agent_rendered.plist");

    #[test]
    fn a_hand_written_agent_and_its_render_hold_the_same_settings() {
        let hand = read("a.plist", HAND.as_bytes()).unwrap();
        assert_eq!(hand["ThrottleInterval"], "30");
        assert_eq!(hand["ProgramArguments[0]"], "\"/usr/bin/python3\"");
        assert!(RENDERED.starts_with("<!-- Managed by nit"));
        assert_eq!(Some(&hand), read("a.plist", RENDERED.as_bytes()).as_ref());
        let disabled = format!("# Managed by nit \u{2014} edit templates/a instead\n{HAND}");
        assert_eq!(
            Some(&hand),
            read("a.plist.disabled", disabled.as_bytes()).as_ref()
        );
    }

    #[test]
    fn the_binary_form_of_a_plist_holds_the_same_settings() {
        let value = plist::Value::from_reader(std::io::Cursor::new(HAND.as_bytes())).unwrap();
        let mut binary = Vec::new();
        value.to_writer_binary(&mut binary).unwrap();
        assert!(binary.starts_with(b"bplist00"));
        assert_eq!(read("a.plist", &binary), read("a.plist", HAND.as_bytes()));
    }

    #[test]
    fn one_changed_value_is_one_changed_setting() {
        let other = HAND.replace("<integer>30</integer>", "<string>30</string>");
        assert_ne!(other, HAND);
        let (a, b) = (
            read("a.plist", HAND.as_bytes()).unwrap(),
            read("a.plist", other.as_bytes()).unwrap(),
        );
        let changed: Vec<&String> = a.keys().filter(|k| a.get(*k) != b.get(*k)).collect();
        assert_eq!(
            changed,
            ["ThrottleInterval"],
            "text 30 is not the number 30"
        );
    }

    #[test]
    fn comments_order_and_layout_are_not_settings_but_structure_is() {
        let same = |f: &str, a: &str, b: &str| {
            let (a, b) = (read(f, a.as_bytes()), read(f, b.as_bytes()));
            assert!(a.is_some() && b.is_some());
            a == b
        };
        assert!(same(
            "c.toml",
            "a = 1\nb = 2\n",
            "# why\nb=2\na  =  1 # x\n"
        ));
        assert!(same(
            "c.json",
            r#"{"a":1,"b":[]}"#,
            "{\n \"b\": [],\n \"a\": 1}"
        ));
        assert!(
            !same("c.toml", "\"a.b\" = 1\n", "[a]\nb = 1\n"),
            "a dot in a key"
        );
        assert!(
            !same("c.toml", "a = [1, 2]\n", "a = [2, 1]\n"),
            "a list's order"
        );
        assert!(!same("c.toml", "a = 1\n", "a = 1.0\n"));
        assert!(!same("c.toml", "a = \"true\"\n", "a = true\n"));
        assert!(
            !same("c.json", r#"{"a":1}"#, r#"{"a":1,"b":[]}"#),
            "an empty list"
        );
    }

    #[test]
    fn what_does_not_parse_or_has_no_parser_has_no_settings() {
        assert!(read("c.toml", b"a = ").is_none());
        assert!(read("a.plist", b"").is_none());
        assert!(read("a.plist", b"<plist><dict>").is_none());
        assert!(read(".zshenv", b"export A=1\n").is_none());
        assert!(read("c.conf", b"a = 1\n").is_none());
    }
}
