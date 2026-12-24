//! Hardened `usvg::Options` factory preventing SVG local-file exfiltration and
//! caching the OS `fontdb` scan once per process.

use resvg::usvg::{self, ImageHrefResolver, Options};
use std::sync::{Arc, OnceLock};

/// Maximum decoded data-URI image payload permitted inside an untrusted SVG (8 MiB).
const MAX_SVG_DATA_URI_BYTES: usize = 8 * 1024 * 1024;

fn shared_svg_fontdb() -> &'static Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    })
}

/// Build safe `usvg::Options` that strictly forbids `<image href="...">` filesystem reads,
/// caps embedded data-URI payloads, and reuses the cached system font database.
#[must_use]
pub(crate) fn safe_usvg_options() -> Options<'static> {
    let default_data = ImageHrefResolver::default_data_resolver();
    Options {
        fontdb: Arc::clone(shared_svg_fontdb()),
        resources_dir: None,
        image_href_resolver: ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(move |mime, data, options| {
                // Bound payload size and block nested SVG-in-SVG recursion bombs.
                if data.len() > MAX_SVG_DATA_URI_BYTES || mime.to_ascii_lowercase().contains("svg")
                {
                    return None;
                }
                default_data(mime, data, options)
            }),
        },
        ..Options::default()
    }
}
