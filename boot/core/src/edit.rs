//! Format-preserving editing of `/boot/rushb/config.toml`, linked only into Linux tooling.
use super::*;
use alloc::string::ToString;
use toml_edit::{Array, DocumentMut, Item, Table, value};

pub fn create(root: &str, rootfstype: &str, entries: &[Entry]) -> Result<String, Error> {
    let mut doc = DocumentMut::new();
    doc["default"] = value("current");
    doc["timeout"] = value(3);
    doc["serial"] = value(true);
    doc["baudrate"] = value(115200);
    doc["linux"] = Item::Table(Table::new());
    doc["linux"]["root"] = value(root);
    doc["linux"]["rootfstype"] = value(rootfstype);
    doc["linux"]["rootflags"] = value(if rootfstype == "btrfs" {
        "subvol=@"
    } else {
        ""
    });
    doc["linux"]["mode"] = value("rw");
    doc["linux"]["cmdline"] = value("");
    publish(doc, entries)
}

pub fn replace_entries(text: &str, entries: &[Entry]) -> Result<String, Error> {
    Config::parse(text)?;
    let doc = text
        .parse::<DocumentMut>()
        .map_err(|_| Error("cannot edit config.toml"))?;
    publish(doc, entries)
}

/// Reassert only the installer's UUID/filesystem identity; retain every other
/// user policy field, including comments and an explicit full cmdline override.
pub fn replace_entries_for_root(
    text: &str,
    entries: &[Entry],
    root: &str,
    rootfstype: &str,
) -> Result<String, Error> {
    replace_entries_for_root_and_default(text, entries, root, rootfstype, None)
}

/// Repair the recovery default when a native package removed its module tree.
pub fn replace_entries_for_root_and_default(
    text: &str,
    entries: &[Entry],
    root: &str,
    rootfstype: &str,
    default: Option<&str>,
) -> Result<String, Error> {
    Config::parse(text)?;
    let mut doc = text
        .parse::<DocumentMut>()
        .map_err(|_| Error("cannot edit config.toml"))?;
    string_value(&mut doc["linux"]["root"], root);
    string_value(&mut doc["linux"]["rootfstype"], rootfstype);
    if let Some(default) = default {
        if doc.get("boot").and_then(Item::as_table).is_some() && !doc.contains_key("default") {
            string_value(&mut doc["boot"]["default"], default);
        } else {
            string_value(&mut doc["default"], default);
        }
    }
    publish(doc, entries)
}

fn string_value(item: &mut Item, text: &str) {
    let decor = item.as_value().map(|v| v.decor().clone());
    *item = value(text);
    if let Some(decor) = decor {
        *item.as_value_mut().expect("string value").decor_mut() = decor;
    }
}

fn publish(mut doc: DocumentMut, entries: &[Entry]) -> Result<String, Error> {
    validate_entries(entries)?;
    let mut section = Table::new();
    section.set_implicit(true);
    for entry in entries {
        let mut fields = doc
            .get("entries")
            .and_then(Item::as_table)
            .and_then(|table| table.get(&entry.name))
            .and_then(Item::as_table)
            .cloned()
            .unwrap_or_default();
        if let Some(v) = &entry.version {
            string_value(&mut fields["version"], v);
        } else {
            fields.remove("version");
        }
        string_value(&mut fields["kernel"], &entry.kernel);
        let decor = fields
            .get("initrds")
            .and_then(Item::as_value)
            .map(|v| v.decor().clone());
        fields["initrds"] = value(entry.initrds.iter().map(String::as_str).collect::<Array>());
        if let Some(decor) = decor {
            *fields["initrds"].as_value_mut().expect("array").decor_mut() = decor;
        }
        if let Some(extra) = &entry.extra_cmdline {
            if fields.contains_key("extra_cmdline") && !fields.contains_key("cmdline") {
                string_value(&mut fields["extra_cmdline"], extra);
            } else {
                string_value(&mut fields["cmdline"], extra);
            }
        } else {
            fields.remove("cmdline");
            fields.remove("extra_cmdline");
        }
        section[&entry.name] = Item::Table(fields);
    }
    doc["entries"] = Item::Table(section);
    let text = doc.to_string();
    Config::parse(&text)?;
    Ok(text)
}
