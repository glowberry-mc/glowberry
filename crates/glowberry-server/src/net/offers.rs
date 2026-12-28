//! What the operator wants a client told or asked before it joins: the bug
//! report link, the code of conduct and the resource pack. Each packet is
//! encoded once at startup and every connection sends the same bytes. With
//! none of them set there is nothing here at all.

use std::{fs, path::Path, sync::Arc};

use bytes::Bytes;
use glowberry_protocol::{encode, packets::config as packet};
use md5::{Digest, Md5};
use tracing::warn;
use uuid::Uuid;

use crate::config::{Config, PackSettings};

/// Where the codes of conduct live, beside `server.properties`.
pub(crate) const CONDUCT_DIR: &str = "codeofconduct";
/// The longest string most packets can carry, in UTF-16 code units.
const MAX_STRING: usize = 32_767;

pub(crate) struct Offers {
    pub links: Option<Bytes>,
    conduct: Vec<Conduct>,
    pub pack: Option<Pack>,
}

struct Conduct {
    /// Lower case, as in `en_us`.
    language: Box<str>,
    packet: Bytes,
}

pub(crate) struct Pack {
    pub id: Uuid,
    pub packet: Bytes,
    pub required: bool,
}

impl Offers {
    /// Warns about settings it can't use, as vanilla does. A code of conduct
    /// that can't be read or sent stops the start instead, so nobody joins
    /// without being asked.
    pub fn load(config: &Config, conduct_dir: &Path) -> Result<Option<Arc<Self>>, String> {
        let offers = Self {
            links: bug_report_link(&config.bug_report_link),
            conduct: if config.code_of_conduct {
                read_conducts(conduct_dir)?
            } else {
                Vec::new()
            },
            pack: pack(&config.resource_pack),
        };
        let empty = offers.links.is_none() && offers.conduct.is_empty() && offers.pack.is_none();
        Ok((!empty).then(|| Arc::new(offers)))
    }

    /// Whether anyone has to answer something before they join.
    pub fn asks(&self) -> bool {
        self.pack.is_some() || !self.conduct.is_empty()
    }

    pub fn pack_required(&self) -> bool {
        self.pack.as_ref().is_some_and(|pack| pack.required)
    }

    /// The code of conduct for a client's language, else American English,
    /// else whichever the folder listed first.
    pub fn conduct(&self, language: &str) -> Option<&Bytes> {
        let find = |language: &str| {
            let mut all = self.conduct.iter();
            all.find(|c| c.language.eq_ignore_ascii_case(language))
        };
        let conduct = find(language).or_else(|| find("en_us"));
        Some(&conduct.or(self.conduct.first())?.packet)
    }
}

fn too_long(text: &str) -> bool {
    text.encode_utf16().count() > MAX_STRING
}

fn bug_report_link(url: &str) -> Option<Bytes> {
    if url.is_empty() {
        return None;
    }
    if !is_web_link(url) || too_long(url) {
        warn!("bug-report-link is not an http or https link, ignoring it");
        return None;
    }
    Some(encode(&packet::BugReportLink(url)))
}

/// Whether the client would take this as a link. It wants a host and escapes
/// for the characters a link can't hold.
pub(crate) fn is_web_link(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !rest.is_empty()
        && !rest.starts_with(['/', '?', '#'])
        && !rest
            .contains(|c: char| c.is_whitespace() || c.is_control() || "\"<>\\^`{|}".contains(c))
        && rest.split('%').skip(1).all(|escape| {
            let hex = escape.get(..2);
            hex.is_some_and(|hex| hex.bytes().all(|c| c.is_ascii_hexdigit()))
        })
}

fn pack(settings: &PackSettings) -> Option<Pack> {
    let url = settings.url.as_str();
    if url.is_empty() {
        return None;
    }
    if too_long(url) {
        warn!("resource-pack is too long to send, offering no pack");
        return None;
    }
    let mut hash = settings.sha1.as_str();
    if hash.is_empty() {
        warn!(
            "resource-pack-sha1 is not set, so clients only fetch the pack again when its address changes"
        );
    } else if hash.len() != packet::MAX_PACK_HASH || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
        warn!("resource-pack-sha1 is not 40 hexadecimal digits");
        // Vanilla sends a wrong hash as it is, and with a longer one than the
        // packet can hold nobody can join.
        if hash.encode_utf16().count() > packet::MAX_PACK_HASH {
            hash = "";
        }
    }
    let prompt = prompt(&settings.prompt);
    let id = if settings.id.is_empty() {
        let id = uuid::Builder::from_md5_bytes(Md5::digest(url).into()).into_uuid();
        warn!("resource-pack-id is not set, using {id} from the pack's address");
        id
    } else if let Some(id) = parse_uuid(&settings.id) {
        id
    } else {
        warn!("resource-pack-id is not a UUID, offering no pack");
        return None;
    };
    Some(Pack {
        id,
        packet: encode(&packet::ResourcePackPush {
            id,
            url,
            hash,
            required: settings.required,
            prompt: prompt.as_ref(),
        }),
        required: settings.required,
    })
}

fn prompt(json: &str) -> Option<glowberry_nbt::Tag> {
    if json.is_empty() {
        return None;
    }
    // Measured in bytes, which keeps every string in it within what NBT holds.
    let value = serde_json::from_str(json).ok();
    let value =
        value.filter(|value| json.len() <= MAX_STRING && crate::packs::meta::component(value));
    if value.is_none() {
        warn!("resource-pack-prompt is not a JSON text component, offering the pack without it");
    }
    Some(crate::game::json_to_nbt(&value?))
}

/// Reads five groups of hexadecimal digits, which can leave out leading zeros
/// as vanilla's can.
fn parse_uuid(text: &str) -> Option<Uuid> {
    let mut id = 0;
    let mut groups = text.split('-');
    for bits in [32, 16, 16, 16, 48] {
        let group = i64::from_str_radix(groups.next()?, 16).ok()?;
        id = id << bits | (group as u128 & ((1 << bits) - 1));
    }
    (text.len() <= 36 && groups.next().is_none()).then(|| Uuid::from_u128(id))
}

/// Every `<language>.txt`, in the folder's own order.
fn read_conducts(dir: &Path) -> Result<Vec<Conduct>, String> {
    let failed = |path: &Path, error: &dyn std::fmt::Display| {
        format!("reading the code of conduct in {}: {error}", path.display())
    };
    let mut conducts = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| failed(dir, &e))? {
        let path = entry.map_err(|e| failed(dir, &e))?.path();
        let name = path.file_name().and_then(|name| name.to_str());
        let Some(language) = name.and_then(|name| name.strip_suffix(".txt")) else {
            continue;
        };
        let text = fs::read_to_string(&path).map_err(|e| failed(&path, &e))?;
        let text = plain_lines(&text);
        if too_long(&text) {
            return Err(failed(&path, &"longer than 32,767 characters"));
        }
        conducts.push(Conduct {
            language: language.to_ascii_lowercase().into(),
            packet: encode(&packet::CodeOfConduct(&text)),
        });
    }
    Ok(conducts)
}

/// Joins the lines with single feeds, without the last one's, and takes out
/// formatting codes.
fn plain_lines(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let text = text.strip_suffix('\n').unwrap_or(&text);
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let code =
            |c: &char| matches!(c.to_ascii_lowercase(), '0'..='9' | 'a'..='f' | 'k'..='o' | 'r');
        if c == '§' && chars.next_if(code).is_some() {
            continue;
        }
        plain.push(c);
    }
    plain
}

#[cfg(test)]
mod tests;
