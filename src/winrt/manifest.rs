//! Minimal AppxManifest.xml <InProcessServer> parser for WinRT activation.
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

static SERVERS: OnceLock<HashMap<String, String>> = OnceLock::new();

fn extract_attr(tag: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=");
    let pos = tag.find(&needle)?;
    let rest = &tag[pos + needle.len()..];
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let inner = &rest[1..];
    let end = inner.find(quote)?;
    Some(inner[..end].to_string())
}

fn parse_inproc_servers(xml: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut cursor = xml;
    while let Some(start) = cursor.find("<InProcessServer") {
        let after_start = &cursor[start..];
        let Some(end) = after_start.find("</InProcessServer>") else {
            break;
        };
        let block = &after_start[..end];
        let path = block.find("<Path>").and_then(|ps| {
            let p = &block[ps + 6..];
            let pe = p.find("</Path>")?;
            Some(p[..pe].trim().to_string())
        });
        if let Some(dll_path) = path.filter(|s| !s.is_empty()) {
            let mut scan = block;
            while let Some(cs) = scan.find("<ActivatableClass") {
                let after_cs = &scan[cs..];
                let Some(ce) = after_cs.find('>') else {
                    break;
                };
                let tag = &after_cs[..ce];
                if let Some(id) = extract_attr(tag, "ActivatableClassId") {
                    map.insert(id, dll_path.clone());
                }
                scan = &after_cs[ce + 1..];
            }
        }
        cursor = &after_start[end + "</InProcessServer>".len()..];
    }
    map
}

fn read_manifest(folder: &Path) -> Option<String> {
    let path = fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("AppxManifest.xml"))
        })?;
    fs::read_to_string(path).ok()
}

/// Register InProcessServer classes from the main package, then its dependencies.
/// The first package that declares a class wins, as in the Windows package graph.
pub fn load_from_folders(folders: &[PathBuf]) {
    let map = collect_servers(folders);
    if !map.is_empty() {
        eprintln!(
            "[upp] registered {} InProcessServer WinRT classes",
            map.len()
        );
    }
    let _ = SERVERS.set(map);
}

fn collect_servers(folders: &[PathBuf]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for folder in folders {
        if let Some(xml) = read_manifest(folder) {
            for (class, dll) in parse_inproc_servers(&xml) {
                map.entry(class).or_insert(dll);
            }
        }
    }
    map
}

pub fn lookup_dll(class_id: &str) -> Option<&'static str> {
    SERVERS.get()?.get(class_id).map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_inproc_server_classes() {
        let xml = r#"
        <Package><Extensions>
          <Extension Category="windows.activatableClass.inProcessServer">
            <InProcessServer>
              <Path>CalcViewModel.dll</Path>
              <ActivatableClass ActivatableClassId="CalculatorApp.Foo" ThreadingModel="both"/>
              <ActivatableClass ActivatableClassId='CalculatorApp.Bar' ThreadingModel='both'/>
            </InProcessServer>
          </Extension>
        </Extensions></Package>"#;
        let map = parse_inproc_servers(xml);
        assert_eq!(
            map.get("CalculatorApp.Foo").map(String::as_str),
            Some("CalcViewModel.dll")
        );
        assert_eq!(
            map.get("CalculatorApp.Bar").map(String::as_str),
            Some("CalcViewModel.dll")
        );
    }

    #[test]
    fn main_package_wins_over_dependencies() {
        let root = std::env::temp_dir().join(format!("upp-manifest-{}", std::process::id()));
        let server = |dll: &str, class: &str| {
            format!(
                "<Package><InProcessServer><Path>{dll}</Path>\
                 <ActivatableClass ActivatableClassId=\"{class}\"/></InProcessServer>\
                 <InProcessServer><Path>{dll}</Path>\
                 <ActivatableClass ActivatableClassId=\"Shared.Class\"/></InProcessServer></Package>"
            )
        };
        let (app, framework) = (root.join("app"), root.join("framework"));
        for (dir, xml) in [
            (&app, server("App.dll", "App.Class")),
            (&framework, server("Fw.dll", "Fw.Class")),
        ] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("appxmanifest.XML"), xml).unwrap();
        }
        let map = collect_servers(&[app, framework, root.join("missing")]);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(map["App.Class"], "App.dll");
        assert_eq!(map["Fw.Class"], "Fw.dll");
        assert_eq!(map["Shared.Class"], "App.dll");
    }
}
