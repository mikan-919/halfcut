//! Fcitx5 addon config and IBus component XML generators (zero external dependencies).

pub const HALFCUT_REPO_URL: &str = "https://github.com/mikan-919/halfcut";
pub const HALFCUT_LINUX_BIN_NAME: &str = "halfcut-linux-ime";

pub fn generate_fcitx5_addon_conf(binary_path: &str, endpoint: &str) -> String {
    let version = env!("CARGO_PKG_VERSION");
    format!(
        "[Addon]\n\
         Name=Halfcut\n\
         Comment=Halfcut zero-dependency O(1) neural Japanese IME\n\
         Category=InputMethod\n\
         Library=libhalfcut_bridge\n\
         Type=SharedLibrary\n\
         Version={version}\n\
         OnDemand=True\n\
         Configurable=True\n\
         \n\
         [Addon/Dependencies]\n\
         0=core:5.0.0\n\
         \n\
         [Halfcut]\n\
         BridgeBinary={binary}\n\
         BridgeArgs=--fcitx5-stdio\n\
         DaemonSocket={endpoint}\n\
         Protocol=jsonl-stdio\n\
         Homepage={HALFCUT_REPO_URL}\n",
        binary = sanitize_ini_value(binary_path),
        endpoint = sanitize_ini_value(endpoint),
    )
}

pub fn generate_ibus_component_xml(binary_path: &str, endpoint: &str) -> String {
    let version = env!("CARGO_PKG_VERSION");
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <component>\n\
           <name>org.freedesktop.IBus.Halfcut</name>\n\
           <description>Halfcut O(1) Neural Japanese IME</description>\n\
           <exec>{binary} --ibus --endpoint {endpoint}</exec>\n\
           <version>{version}</version>\n\
           <author>Halfcut Project</author>\n\
           <license>MIT OR Apache-2.0</license>\n\
           <homepage>{HALFCUT_REPO_URL}</homepage>\n\
           <textdomain>ibus-halfcut</textdomain>\n\
           <engines>\n\
             <engine>\n\
               <name>halfcut-jp</name>\n\
               <language>ja</language>\n\
               <license>MIT OR Apache-2.0</license>\n\
               <author>Halfcut Project</author>\n\
               <layout>jp</layout>\n\
               <longname>Halfcut Japanese</longname>\n\
               <description>Zero-dependency neural Japanese input method</description>\n\
               <rank>90</rank>\n\
               <symbol>&#x3042;</symbol>\n\
             </engine>\n\
           </engines>\n\
         </component>\n",
        binary = xml_escape(binary_path),
        endpoint = xml_escape(endpoint),
    )
}

fn sanitize_ini_value(input: &str) -> String {
    input.chars().filter(|&c| c != '\r' && c != '\n').collect()
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}
