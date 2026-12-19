//! Fcitx5 addon config and IBus component XML generators (zero external dependencies).

pub fn generate_fcitx5_addon_conf(binary_path: &str, socket_path: &str) -> String {
    format!(
        "[Addon]\n\
         Name=Halfcut\n\
         Comment=Halfcut zero-dependency O(1) neural Japanese IME\n\
         Category=InputMethod\n\
         Library=libhalfcut_bridge\n\
         Type=SharedLibrary\n\
         Version=0.1.0\n\
         OnDemand=True\n\
         Configurable=True\n\
         \n\
         [Addon/Dependencies]\n\
         0=core:5.0.0\n\
         \n\
         [Halfcut]\n\
         BridgeBinary={binary}\n\
         DaemonSocket={socket}\n\
         Protocol=jsonl-stdio\n",
        binary = sanitize_ini_value(binary_path),
        socket = sanitize_ini_value(socket_path),
    )
}

pub fn generate_ibus_component_xml(binary_path: &str, socket_path: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <component>\n\
           <name>org.freedesktop.IBus.Halfcut</name>\n\
           <description>Halfcut O(1) Neural Japanese IME</description>\n\
           <exec>{binary} --daemon {socket}</exec>\n\
           <version>0.1.0</version>\n\
           <author>Halfcut Project</author>\n\
           <license>MIT OR Apache-2.0</license>\n\
           <homepage>https://example.invalid/halfcut</homepage>\n\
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
        socket = xml_escape(socket_path),
    )
}

fn sanitize_ini_value(input: &str) -> String {
    input
        .chars()
        .filter(|&c| c != '\r' && c != '\n')
        .collect()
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
