use std::env;
use std::fs;
use std::path::Path;

const PLACEHOLDER: &str = "/*__VID2LOCAL_SESSION_JSON__*/null";

const FALLBACK_HTML: &str = r#"<!DOCTYPE html>
<html lang="es">
<head>
<meta charset="utf-8">
<title>Vid2Local</title>
</head>
<body>
<script>
var __VID2LOCAL__ = /*__VID2LOCAL_SESSION_JSON__*/null;
</script>
</body>
</html>
"#;

fn main() {
    let web_index = Path::new("../web/index.html");
    println!("cargo:rerun-if-changed=../web/index.html");

    let out_dir = env::var("OUT_DIR").expect("OUT_DIR must be set by Cargo");
    let dest_path = Path::new(&out_dir).join("embedded_index.html");

    let html = if web_index.exists() {
        let content = fs::read_to_string(web_index)
            .expect("failed to read ../web/index.html");
        let count = content.matches(PLACEHOLDER).count();
        assert_eq!(
            count, 1,
            "../web/index.html must contain placeholder `{PLACEHOLDER}` exactly once, found {count}"
        );
        content
    } else {
        FALLBACK_HTML.to_string()
    };

    fs::write(&dest_path, html).expect("failed to write OUT_DIR/embedded_index.html");
}
