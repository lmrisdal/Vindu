//! Reading the list of images (editions) in `install.wim` or `install.esd`.
//!
//! A WIM file starts with a fixed header that says where its XML
//! description is. That XML, in UTF-16, lists every image with its index,
//! name, edition ID, architecture and languages.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{Context as _, Result, bail};

/// One image in a WIM file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub index: u32,
    pub name: String,
    /// E.g. `Professional`.
    pub edition_id: String,
    /// `amd64` or `arm64`.
    pub arch: &'static str,
    /// The default language, e.g. `en-US`.
    pub language: String,
}

pub fn images(path: &Path) -> Result<Vec<Image>> {
    let mut file =
        File::open(path).with_context(|| format!("could not open {}", path.display()))?;
    let mut header = [0u8; 208];
    file.read_exact(&mut header)
        .with_context(|| format!("could not read {}", path.display()))?;
    if &header[..8] != b"MSWIM\0\0\0" {
        bail!("{} is not a WIM file", path.display());
    }
    // The XML resource header: 7 bytes of size and a flags byte, then the
    // offset.
    let size = u64::from_le_bytes(header[72..80].try_into().unwrap()) & 0x00ff_ffff_ffff_ffff;
    let offset = u64::from_le_bytes(header[80..88].try_into().unwrap());
    if size == 0 || size > 64 << 20 {
        bail!("{} has no image list", path.display());
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut xml = vec![0u8; size as usize];
    file.read_exact(&mut xml)
        .with_context(|| format!("could not read the image list of {}", path.display()))?;
    let units: Vec<u16> = xml
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let text = String::from_utf16_lossy(&units);
    Ok(parse(text.trim_start_matches('\u{feff}')))
}

/// The images in a WIM's XML description.
fn parse(xml: &str) -> Vec<Image> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<IMAGE ") {
        let after = &rest[start..];
        let end = after.find("</IMAGE>").map_or(after.len(), |e| e + 8);
        let block = &after[..end];
        rest = &after[end..];
        let Some(index) = block
            .split_once("INDEX=\"")
            .and_then(|(_, r)| r.split_once('"'))
            .and_then(|(n, _)| n.parse().ok())
        else {
            continue;
        };
        let arch = match tag(block, "ARCH").as_deref() {
            Some("12") => "arm64",
            _ => "amd64",
        };
        let languages = tag(block, "LANGUAGES").unwrap_or_default();
        out.push(Image {
            index,
            name: tag(block, "NAME").unwrap_or_default(),
            edition_id: tag(block, "EDITIONID").unwrap_or_default(),
            arch,
            language: tag(&languages, "DEFAULT")
                .or_else(|| tag(&languages, "LANGUAGE"))
                .unwrap_or_default(),
        });
    }
    out
}

/// The text of the first `<name>` element in `xml`, unescaped.
fn tag(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{name}>"))? + start;
    Some(
        xml[start..end]
            .trim()
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_image_list() {
        let xml = r#"<WIM><TOTALBYTES>1</TOTALBYTES>
<IMAGE INDEX="1"><WINDOWS><ARCH>9</ARCH><EDITIONID>Core</EDITIONID>
<LANGUAGES><LANGUAGE>nb-NO</LANGUAGE><DEFAULT>nb-NO</DEFAULT></LANGUAGES></WINDOWS>
<NAME>Windows 11 Home</NAME></IMAGE>
<IMAGE INDEX="6"><WINDOWS><ARCH>12</ARCH><EDITIONID>Professional</EDITIONID>
<LANGUAGES><LANGUAGE>en-US</LANGUAGE></LANGUAGES></WINDOWS>
<NAME>Windows 11 Pro &amp; more</NAME></IMAGE></WIM>"#;
        let images = parse(xml);
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].edition_id, "Core");
        assert_eq!(images[0].language, "nb-NO");
        assert_eq!(images[0].arch, "amd64");
        assert_eq!(images[1].index, 6);
        assert_eq!(images[1].name, "Windows 11 Pro & more");
        assert_eq!(images[1].arch, "arm64");
        assert_eq!(images[1].language, "en-US");
    }
}
