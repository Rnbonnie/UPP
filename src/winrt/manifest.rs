//! Minimal AppxManifest.xml <InProcessServer> parser for WinRT activation.
use std::{collections::HashMap, fs, path::Path, sync::OnceLock};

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

pub fn load_from_folder(folder: &Path) {
    let Ok(rd) = fs::read_dir(folder) else {
        return;
    };
    let manifest = rd
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("AppxManifest.xml"))
        });
    let Some(path) = manifest else {
        return;
    };
    let Ok(xml) = fs::read_to_string(path) else {
        return;
    };
    let map = parse_inproc_servers(&xml);
    if !map.is_empty() {
        eprintln!("[upp] registered {} InProcessServer WinRT classes", map.len());
    }
    let _ = SERVERS.set(map);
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
        assert_eq!(map.get("CalculatorApp.Foo").map(String::as_str), Some("CalcViewModel.dll"));
        assert_eq!(map.get("CalculatorApp.Bar").map(String::as_str), Some("CalcViewModel.dll"));
    }
}
