// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! Mods packed with an installer that asks what to install (`fomod/ModuleConfig.xml`, read by the PC's mod
//! managers). Here nothing is asked: what the mod recommends is taken, and the choices stand in a text file
//! beside the mod, where the player can change them and cook again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// An XML element: what this format needs of XML.
#[derive(Debug, Default)]
struct Node {
    name: String,
    fields: HashMap<String, String>,
    text: String,
    inside: Vec<Node>,
}

impl Node {
    fn child(&self, name: &str) -> Option<&Node> {
        self.inside.iter().find(|n| n.name.eq_ignore_ascii_case(name))
    }

    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.inside.iter().filter(move |n| n.name.eq_ignore_ascii_case(name))
    }

    /// The elements two levels down: `<files><file/>...`.
    fn list<'a>(&'a self, outer: &'a str, inner: &'a str) -> Vec<&'a Node> {
        self.child(outer).map(|o| o.all(inner).collect()).unwrap_or_default()
    }

    fn field(&self, name: &str) -> &str {
        self.fields.get(name).map_or("", String::as_str)
    }
}

/// The text of a file in UTF-8, or UTF-16 with its mark, as these installers come.
fn text_of(b: &[u8]) -> String {
    let wide = |f: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b[2..].chunks_exact(2).map(|c| f([c[0], c[1]])).collect::<Vec<_>>());
    match b {
        [0xFF, 0xFE, ..] => wide(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => wide(u16::from_be_bytes),
        _ => String::from_utf8_lossy(b).trim_start_matches('\u{feff}').to_string(),
    }
}

fn plain(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#13;", "").replace("&#10;", " ").replace("&amp;", "&")
}

fn parse(text: &str) -> Option<Node> {
    let mut open = vec![Node::default()];
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        open.last_mut()?.text += &plain(&rest[..at]);
        rest = &rest[at..];
        let skip = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>"), ("<!", ">")].into_iter().find(|(a, _)| rest.starts_with(a));
        if let Some((_, end)) = skip {
            rest = &rest[rest.find(end)? + end.len()..];
            continue;
        }
        // The tag's end: a `>` outside of quotes.
        let mut quote = None;
        let end = rest.char_indices().find(|&(_, c)| match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
                false
            }
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                false
            }
            None => c == '>',
        })?.0;
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        if tag.starts_with('/') {
            let done = open.pop()?;
            open.last_mut()?.inside.push(done);
            continue;
        }
        let (tag, empty) = tag.strip_suffix('/').map_or((tag, false), |t| (t, true));
        let (name, mut fields) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
        let mut node = Node { name: name.to_string(), ..Node::default() };
        while let Some((key, after)) = fields.split_once('=') {
            let after = after.trim_start();
            let q = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
            let (value, more) = after[1..].split_once(q)?;
            node.fields.insert(key.trim().to_string(), plain(value));
            fields = more;
        }
        if empty {
            open.last_mut()?.inside.push(node);
        } else {
            open.push(node);
        }
        if open.len() > 64 {
            return None;
        }
    }
    (open.len() == 1).then(|| open.pop()).flatten()
}

/// What the player's choices file holds: `step / group / option` -> taken or not. One marked `[-]` could not be
/// taken when the file was written (an add-on it needs was missing), which is no word of the player's.
type Choices = HashMap<String, bool>;

fn read_choices(text: &str) -> Choices {
    text.trim_start_matches('\u{feff}').lines().filter(|l| l.trim().starts_with("[x]") || l.trim().starts_with("[ ]")).filter_map(|l| Some((l.trim().get(3..)?.trim().to_lowercase(), l.trim().starts_with("[x]")))).collect()
}

struct Plan<'a> {
    /// Files and folders to put in, the later over the earlier.
    install: Vec<(i32, &'a Node)>,
    /// The choices as a text for the player.
    choices: String,
    /// What was taken, for the screen.
    taken: Vec<String>,
}

/// Whether a dependency holds. A file counts as there when it is one of `plugins`, the game's own.
fn holds(n: &Node, flags: &HashMap<String, String>, plugins: &[&str]) -> bool {
    let any = n.field("operator").eq_ignore_ascii_case("or");
    let mut each = n.inside.iter().filter_map(|d| match d.name.to_ascii_lowercase().as_str() {
        "flagdependency" => Some(flags.get(d.field("flag")).map_or("", String::as_str) == d.field("value")),
        "filedependency" => {
            let there = plugins.iter().any(|p| p.eq_ignore_ascii_case(d.field("file")));
            Some(there != d.field("state").eq_ignore_ascii_case("missing") && !(there && d.field("state").eq_ignore_ascii_case("inactive")))
        }
        "dependencies" => Some(holds(d, flags, plugins)),
        // The game's and the installer's versions.
        _ => None,
    });
    if any { each.any(|h| h) } else { each.all(|h| h) }
}

fn plan<'a>(config: &'a Node, had: &Choices, plugins: &[&str]) -> Plan<'a> {
    let mut out = Plan { install: Vec::new(), choices: String::new(), taken: Vec::new() };
    let mut flags: HashMap<String, String> = HashMap::new();
    let put = |files: Option<&'a Node>, install: &mut Vec<(i32, &'a Node)>| {
        install.extend(files.iter().flat_map(|f| &f.inside).map(|f| (f.field("priority").parse().unwrap_or(0), f)));
    };
    put(config.child("requiredInstallFiles"), &mut out.install);
    for step in config.list("installSteps", "installStep") {
        if step.child("visible").is_some_and(|v| !holds(v.child("dependencies").unwrap_or(v), &flags, plugins)) {
            continue;
        }
        for group in step.list("optionalFileGroups", "group") {
            let options = group.list("plugins", "plugin");
            let kind = |p: &Node| {
                let d = p.child("typeDescriptor");
                let fixed = d.and_then(|d| d.child("type")).map(|t| t.field("name").to_ascii_lowercase());
                fixed.or_else(|| {
                    let by = d?.child("dependencyType")?;
                    let fits = by.list("patterns", "pattern").into_iter().find(|p| p.child("dependencies").is_some_and(|d| holds(d, &flags, plugins)));
                    Some(fits.and_then(|p| p.child("type")).or_else(|| by.child("defaultType"))?.field("name").to_ascii_lowercase())
                })
                .unwrap_or_default()
            };
            let kinds: Vec<String> = options.iter().map(|p| kind(p)).collect();
            let key = |p: &Node| format!("{} / {} / {}", step.field("name").trim(), group.field("name").trim(), p.field("name").trim());
            let rule = group.field("type").to_ascii_lowercase();
            let (one, some) = (matches!(rule.as_str(), "selectexactlyone" | "selectatmostone"), matches!(rule.as_str(), "selectexactlyone" | "selectatleastone"));
            let said: Vec<Option<bool>> = options.iter().map(|p| had.get(&key(p).to_lowercase()).copied()).collect();
            let mut on: Vec<bool> = (0..options.len())
                .map(|i| match kinds[i].as_str() {
                    _ if rule == "selectall" => true,
                    "required" => true,
                    "notusable" => false,
                    k => said[i].unwrap_or(k == "recommended"),
                })
                .collect();
            if some && !on.contains(&true) {
                if let Some(i) = kinds.iter().position(|k| k != "notusable") {
                    on[i] = true;
                }
            }
            if one {
                // Of several, the player's own before what the mod recommends.
                let keep = on.iter().zip(&said).position(|(o, s)| *o && *s == Some(true)).or_else(|| on.iter().position(|o| *o));
                on.iter_mut().enumerate().for_each(|(i, o)| *o = Some(i) == keep);
            }
            let rule = if one { "one of these" } else if some { "one or more of these" } else { "any of these" };
            out.choices += &format!("# {} / {}: {rule}\r\n", step.field("name").trim(), group.field("name").trim());
            for ((p, on), kind) in options.iter().zip(&on).zip(&kinds) {
                let mark = if *on { "x" } else if kind == "notusable" { "-" } else { " " };
                out.choices += &format!("[{mark}] {}\r\n", key(p));
                if *on {
                    out.taken.push(p.field("name").trim().to_string());
                    put(p.child("files"), &mut out.install);
                    for f in p.list("conditionFlags", "flag") {
                        flags.insert(f.field("name").to_string(), f.text.trim().to_string());
                    }
                }
            }
        }
    }
    if let Some(c) = config.child("conditionalFileInstalls") {
        for p in c.list("patterns", "pattern") {
            if p.child("dependencies").is_none_or(|d| holds(d, &flags, plugins)) {
                put(p.child("files"), &mut out.install);
            }
        }
    }
    out.install.sort_by_key(|i| i.0);
    out
}

/// `path` in `dir` without regard to case; None for one that leads outside or is not there.
fn inside(dir: &Path, path: &str) -> Option<PathBuf> {
    let mut at = dir.to_path_buf();
    for part in path.split(['\\', '/']).filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." || part.contains(':') {
            return None;
        }
        at = std::fs::read_dir(&at).ok()?.flatten().find(|e| e.file_name().eq_ignore_ascii_case(part))?.path();
    }
    Some(at)
}

fn put(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        for e in std::fs::read_dir(from)?.flatten() {
            put(&e.path(), &to.join(e.file_name()))?;
        }
        return Ok(());
    }
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    let _ = std::fs::remove_file(to);
    // The same file twice on the drive is not needed (another drive or file system has to copy).
    std::fs::hard_link(from, to).or_else(|_| std::fs::copy(from, to).map(drop))
}

/// Where the installer lies in an unpacked mod: at its top, or in a folder that is alone there.
fn config_in(top: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut at = top.to_path_buf();
    for _ in 0..4 {
        if let Some(c) = inside(&at, "fomod/ModuleConfig.xml") {
            return Some((at, c));
        }
        let mut folders = std::fs::read_dir(&at).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir());
        at = match (folders.next(), folders.next()) {
            (Some(one), None) => one,
            _ => return None,
        };
    }
    None
}

/// Installs the mod unpacked in `top` into `to` (made anew) if it has an installer: what was taken. The choices are
/// read from `choices` and written there again.
pub fn install(top: &Path, to: &Path, choices: &Path, plugins: &[&str]) -> Option<Result<Vec<String>, String>> {
    let (root, file) = config_in(top)?;
    let made = || -> Result<Vec<String>, String> {
        let doc = parse(&text_of(&std::fs::read(&file).map_err(|e| e.to_string())?)).ok_or("its installer (ModuleConfig.xml) does not read")?;
        let config = doc.child("config").ok_or("its installer (ModuleConfig.xml) has nothing in it")?;
        let had = std::fs::read_to_string(choices).unwrap_or_default();
        let plan = plan(config, &read_choices(&had), plugins);
        if to.exists() {
            std::fs::remove_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
        }
        std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
        for (_, f) in &plan.install {
            let source = f.field("source");
            let Some(from) = inside(&root, source) else { continue };
            let wanted = f.fields.get("destination").map(String::as_str);
            // No destination: a file keeps its own path, a folder's contents go to the top.
            let place = match wanted {
                Some(d) if from.is_dir() || !(d.is_empty() || d.ends_with(['\\', '/'])) => d.to_string(),
                Some(d) => format!("{d}/{}", from.file_name().unwrap_or_default().to_string_lossy()),
                None if from.is_dir() => String::new(),
                None => source.to_string(),
            };
            let mut dest = to.to_path_buf();
            for part in place.split(['\\', '/']).filter(|p| !p.is_empty() && *p != ".") {
                if part == ".." || part.contains(':') {
                    return Err(format!("its installer names a place outside the game ({place})"));
                }
                // (Written `Textures` here and `textures` there: one folder on Windows.)
                dest.push(part);
            }
            put(&from, &dest).map_err(|e| format!("{}: {e}", from.display()))?;
        }
        if !plan.choices.is_empty() {
            let text = format!("# What this mod's installer offers. [x] is taken, [ ] is not, [-] cannot be with this copy of the game; change it and run nvv-cooker again.\r\n{}", plan.choices);
            if text != had {
                std::fs::write(choices, text).map_err(|e| format!("{}: {e}", choices.display()))?;
            }
        }
        Ok(plan.taken)
    };
    Some(made())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = r#"<?xml version="1.0"?><!-- c > --><config xmlns:xsi="x">
      <moduleName>M</moduleName>
      <requiredInstallFiles><file source="core\Main.esp" destination="Main.esp"/></requiredInstallFiles>
      <installSteps order="Explicit"><installStep name="Look"><optionalFileGroups>
        <group name="Size" type="SelectExactlyOne"><plugins order="Explicit">
          <plugin name="Big &amp; sharp"><files><folder source="big" destination=""/></files><conditionFlags><flag name="s">big</flag></conditionFlags>
            <typeDescriptor><type name="Optional"/></typeDescriptor></plugin>
          <plugin name="Small"><files><folder source="small" destination=""/></files><conditionFlags><flag name="s">small</flag></conditionFlags>
            <typeDescriptor><type name="Recommended"/></typeDescriptor></plugin>
        </plugins></group>
        <group name="More" type="SelectAny"><plugins>
          <plugin name="Dead Money patch"><files><file source="core\dm.esp"/></files><typeDescriptor><dependencyType><defaultType name="NotUsable"/>
            <patterns><pattern><dependencies><fileDependency file="DeadMoney.esm" state="Active"/></dependencies><type name="Recommended"/></pattern></patterns></dependencyType></typeDescriptor></plugin>
        </plugins></group>
      </optionalFileGroups></installStep></installSteps>
      <conditionalFileInstalls><patterns><pattern><dependencies operator="And"><flagDependency flag="s" value="big"/></dependencies>
        <files><file source="core\glow.dds" destination="textures\glow.dds" priority="1"/></files></pattern></patterns></conditionalFileInstalls>
    </config>"#;

    #[test]
    fn an_installers_defaults_are_taken_and_the_players_choices_kept() {
        let d = std::env::temp_dir().join(format!("nvv-fomod-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (f, t) in [("m/Mod/FOMod/moduleconfig.xml", CONFIG), ("m/Mod/Core/main.esp", "e"), ("m/Mod/core/dm.esp", "dm"), ("m/Mod/core/glow.dds", "g"), ("m/Mod/big/textures/a.dds", "big"), ("m/Mod/small/Textures/a.dds", "small")] {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), t).unwrap();
        }
        let choices = d.join("choices.txt");
        let go = |own: &[&str]| install(&d.join("m"), &d.join("to"), &choices, own).unwrap().unwrap();
        let read = |f: &str| std::fs::read_to_string(d.join("to").join(f)).ok();
        assert_eq!(go(&["FalloutNV.esm"]), ["Small"]);
        assert_eq!((read("Main.esp"), read("textures/a.dds"), read("textures/glow.dds"), read("core/dm.esp")), (Some("e".into()), Some("small".into()), None, None));
        let text = std::fs::read_to_string(&choices).unwrap();
        assert!(text.contains("[ ] Look / Size / Big & sharp\r\n[x] Look / Size / Small\r\n") && text.contains("[-] Look / More / Dead Money patch"), "{text}");
        std::fs::write(&choices, text.replace("[ ] Look / Size / Big", "[x] Look / Size / Big")).unwrap();
        // Both marked: one is allowed, and the first of the player's is it.
        assert_eq!(go(&["FalloutNV.esm", "DeadMoney.esm"]), ["Big & sharp", "Dead Money patch"]);
        assert_eq!((read("textures/a.dds"), read("textures/glow.dds"), read("core/dm.esp")), (Some("big".into()), Some("g".into()), Some("dm".into())));
        assert!(install(&d.join("to"), &d.join("x"), &choices, &[]).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn an_installer_in_wide_letters_reads_and_a_broken_one_does_not() {
        let wide: Vec<u8> = [0xFF, 0xFE].into_iter().chain("<config a='1 > 0'/>".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(parse(&text_of(&wide)).unwrap().child("config").unwrap().field("a"), "1 > 0");
        assert!(parse("<config><a></config>").is_none() && parse("<config").is_none());
    }
}
