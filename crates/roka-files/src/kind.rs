//! What a file is, told by its bytes and not by its name: by how it begins, or, where it is an archive (zip), as those of an
//! office are, by the names of what is in it. Nothing of an archive is unpacked: only its directory is read, and of that no more
//! than a little.

use anyhow::Context as _;
use futures_util::TryStreamExt;
use roka_web::{FileType, Told};

use crate::Place;

/// How much of the beginning tells what a file is.
pub(crate) const HEAD: usize = 512;

/// What none of them is.
const NONE: &str = "application/octet-stream";
const ZIP: &str = "application/zip";

/// Those Roka tells. One of several rows is enough.
const KNOWN: &[FileType] = &[
    begins("image/jpeg", &[(0, b"\xFF\xD8\xFF")]),
    begins("image/png", &[(0, b"\x89PNG\r\n\x1a\n")]),
    begins("image/gif", &[(0, b"GIF87a"), (0, b"GIF89a")]),
    // Behind `RIFF` and its length.
    begins("image/webp", &[(8, b"WEBP")]),
    begins("application/pdf", &[(0, b"%PDF-")]),
    begins(ZIP, &[(0, b"PK\x03\x04")]),
    begins(
        "video/mp4",
        &[
            (4, b"ftypisom"),
            (4, b"ftypiso2"),
            (4, b"ftypmp41"),
            (4, b"ftypmp42"),
            (4, b"ftypavc1"),
        ],
    ),
    DOCX,
    XLSX,
    PPTX,
    DOCM,
    XLSM,
    PPTM,
];

/// A text of an office (Word). One that is locked by a password is not told to be one: nobody sees what is in it.
pub const DOCX: FileType = FileType {
    name: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    told: Told::Holds(|names| office(names, "word/document.xml") && !macros(names)),
};
/// A text with programs in it that run on the machine of whoever opens it, whatever it says it is.
pub const DOCM: FileType = FileType {
    name: "application/vnd.ms-word.document.macroenabled.12",
    told: Told::Holds(|names| office(names, "word/document.xml") && macros(names)),
};
/// A workbook of an office (Excel).
pub const XLSX: FileType = FileType {
    name: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    told: Told::Holds(|names| office(names, "xl/workbook.xml") && !macros(names)),
};
/// Slides (PowerPoint).
pub const PPTX: FileType = FileType {
    name: "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    told: Told::Holds(|names| office(names, "ppt/presentation.xml") && !macros(names)),
};
/// A workbook with programs in it.
pub const XLSM: FileType = FileType {
    name: "application/vnd.ms-excel.sheet.macroenabled.12",
    told: Told::Holds(|names| office(names, "xl/workbook.xml") && macros(names)),
};
/// Slides with programs in them.
pub const PPTM: FileType = FileType {
    name: "application/vnd.ms-powerpoint.presentation.macroenabled.12",
    told: Told::Holds(|names| office(names, "ppt/presentation.xml") && macros(names)),
};

/// Whether what is in an archive is what an office program writes, with this as the main part of it: for a type of one's own.
pub fn office(names: &[&str], main: &str) -> bool {
    let has = |name: &str| names.iter().any(|n| n.eq_ignore_ascii_case(name));
    has("[Content_Types].xml") && has(main)
}

/// Whether there are programs in it.
pub fn macros(names: &[&str]) -> bool {
    names
        .iter()
        .any(|name| name.to_ascii_lowercase().ends_with("vbaproject.bin"))
}

const fn begins(name: &'static str, with: &'static [(usize, &'static [u8])]) -> FileType {
    FileType {
        name,
        told: Told::Begins(with),
    }
}

/// How the files of one system are told: those Roka knows, and those its modules add.
pub(crate) struct Kinds(Vec<FileType>);

/// What the beginning of a file says of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Seen {
    Is(&'static str),
    /// An archive: what is in it says more, once it is there whole.
    Archive,
}

impl Kinds {
    pub(crate) fn new() -> Self {
        Self(KNOWN.to_vec())
    }
    pub(crate) fn add(&mut self, more: &[FileType]) {
        self.0.extend_from_slice(more);
    }
    /// The types a file can be told to be.
    pub(crate) fn names(&self) -> Vec<&'static str> {
        let mut all: Vec<&'static str> = Vec::new();
        for kind in &self.0 {
            if !all.contains(&kind.name) {
                all.push(kind.name);
            }
        }
        all
    }

    /// By its first bytes ([`HEAD`]): of those it begins as, the one that says most; else the first that knows it by a look.
    pub(crate) fn by_head(&self, head: &[u8]) -> Seen {
        let head = head.get(..HEAD).unwrap_or(head);
        let said = |kind: &FileType| match kind.told {
            Told::Begins(any) => any
                .iter()
                .filter(|(at, says)| head.get(*at..).is_some_and(|there| there.starts_with(says)))
                .map(|(_, says)| says.len())
                .max(),
            Told::Holds(_) | Told::By(_) => None,
        };
        let begins = self.0.iter().filter_map(|k| Some((said(k)?, k.name)));
        if let Some((_, name)) = begins.max_by_key(|(most, _)| *most) {
            return if name == ZIP {
                Seen::Archive
            } else {
                Seen::Is(name)
            };
        }
        let looks = |kind: &&FileType| matches!(kind.told, Told::By(looks) if looks(head));
        Seen::Is(self.0.iter().find(looks).map_or(NONE, |k| k.name))
    }

    /// Whether one of these is an archive, told by what is in it.
    pub(crate) fn looks_inside(&self, types: &[&str]) -> bool {
        self.0
            .iter()
            .any(|k| matches!(k.told, Told::Holds(_)) && types.contains(&k.name))
    }

    /// What an archive is that is kept whole at `at`. Those the modules add are asked first.
    pub(crate) async fn by_inside(
        &self,
        place: &Place,
        at: &str,
        size: u64,
    ) -> anyhow::Result<&'static str> {
        let Some(names) = names_in(place, at, size).await? else {
            return Ok(ZIP);
        };
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let is = |kind: &&FileType| matches!(kind.told, Told::Holds(holds) if holds(&names));
        Ok(self.0.iter().rev().find(is).map_or(ZIP, |k| k.name))
    }
}

/// Whether a file of this type, opened on the system's own address, would run in the reader's name: it is never kept. Or it is no
/// type at all.
pub(crate) fn runs(name: &str) -> bool {
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".+-_".contains(&b))
    };
    let Some((family, kind)) = name.split_once('/') else {
        return true;
    };
    !plain(family)
        || !plain(kind)
        || kind.contains("html")
        || kind.contains("javascript")
        || kind.contains("ecmascript")
        || kind == "xml"
        || kind.ends_with("+xml")
        || name == "text/xsl"
}

/// The end of an archive says where its directory is: 22 bytes, and a remark of up to 65535 behind them.
const END: u64 = 22 + 65_535;
/// More of a directory is not read: tens of thousands of names.
const DIRECTORY: u64 = 4 << 20;

/// The names in an archive as its directory has them. None: it has none that can be read, one that is too large, or two of one
/// name (which of them is meant, two readers would not agree on).
async fn names_in(place: &Place, at: &str, size: u64) -> anyhow::Result<Option<Vec<String>>> {
    let some = async |from: u64, to: u64| -> anyhow::Result<Vec<u8>> {
        let all: Vec<bytes::Bytes> = place
            .get_part(at, from, to)
            .await?
            .try_collect()
            .await
            .context("files: read")?;
        Ok(all.concat())
    };
    if size < 22 {
        return Ok(None);
    }
    let end = some(size.saturating_sub(END), size - 1).await?;
    let Some((from, long)) = directory(&end) else {
        return Ok(None);
    };
    if long == 0 || long > DIRECTORY || from + long > size {
        return Ok(None);
    }
    let directory = some(from, from + long - 1).await?;
    Ok(names(&directory).filter(|names| {
        let once: std::collections::BTreeSet<&String> = names.iter().collect();
        once.len() == names.len()
    }))
}

fn number(bytes: &[u8], at: usize, long: usize) -> Option<u64> {
    let bytes = bytes.get(at..at + long)?;
    Some(bytes.iter().rev().fold(0, |n, b| n << 8 | u64::from(*b)))
}

/// Where the directory begins and how long it is, by the last bytes of an archive.
fn directory(end: &[u8]) -> Option<(u64, u64)> {
    let at = (0..=end.len().checked_sub(22)?).rev().find(|at| {
        // The remark goes to the very end: one that is written in a remark is none.
        end.get(*at..).is_some_and(|x| x.starts_with(b"PK\x05\x06"))
            && number(end, at + 20, 2).is_some_and(|remark| {
                usize::try_from(remark).is_ok_and(|remark| at + 22 + remark == end.len())
            })
    })?;
    Some((number(end, at + 16, 4)?, number(end, at + 12, 4)?))
}

fn names(mut directory: &[u8]) -> Option<Vec<String>> {
    let mut all = Vec::new();
    while !directory.is_empty() {
        if !directory.starts_with(b"PK\x01\x02") {
            return None;
        }
        let long = |at| usize::try_from(number(directory, at, 2)?).ok();
        let (name, more, remark) = (long(28)?, long(30)?, long(32)?);
        all.push(String::from_utf8_lossy(directory.get(46..46 + name)?).into_owned());
        directory = directory.get(46 + name + more + remark..)?;
    }
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An archive of files that are empty, said to be larger than any disk.
    fn archive(files: &[&str]) -> Vec<u8> {
        let (mut all, mut directory) = (Vec::new(), Vec::new());
        for name in files {
            let at = u32::try_from(all.len()).unwrap();
            let long = u16::try_from(name.len()).unwrap();
            all.extend_from_slice(b"PK\x03\x04");
            all.extend_from_slice(&[0; 22]);
            all.extend_from_slice(&long.to_le_bytes());
            all.extend_from_slice(&[0; 2]);
            all.extend_from_slice(name.as_bytes());
            directory.extend_from_slice(b"PK\x01\x02");
            directory.extend_from_slice(&[0; 20]);
            directory.extend_from_slice(&u32::MAX.to_le_bytes());
            directory.extend_from_slice(&long.to_le_bytes());
            directory.extend_from_slice(&[0; 12]);
            directory.extend_from_slice(&at.to_le_bytes());
            directory.extend_from_slice(name.as_bytes());
        }
        let (at, long) = (all.len(), directory.len());
        all.extend_from_slice(&directory);
        all.extend_from_slice(b"PK\x05\x06");
        all.extend_from_slice(&[0; 8]);
        all.extend_from_slice(&u32::try_from(long).unwrap().to_le_bytes());
        all.extend_from_slice(&u32::try_from(at).unwrap().to_le_bytes());
        all.extend_from_slice(&[0; 2]);
        all
    }

    async fn told(kinds: &Kinds, bytes: Vec<u8>) -> &'static str {
        if let Seen::Is(name) = kinds.by_head(&bytes) {
            return name;
        }
        let folder = tempfile::tempdir().unwrap();
        let place = Place::open(folder.path().to_str().unwrap()).unwrap();
        let size = u64::try_from(bytes.len()).unwrap();
        place.put("it", crate::whole(bytes)).await.unwrap();
        kinds.by_inside(&place, "it", size).await.unwrap()
    }

    #[test]
    fn what_it_is_is_read_from_its_first_bytes() {
        let kinds = Kinds::new();
        for (head, is) in [
            (b"\xFF\xD8\xFF\xE0".as_slice(), Seen::Is("image/jpeg")),
            (b"PK\x03\x04", Seen::Archive),
            (b"<html>", Seen::Is(NONE)),
            (
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
                Seen::Is(NONE),
            ),
            (b"", Seen::Is(NONE)),
        ] {
            assert_eq!(kinds.by_head(head), is);
        }
    }

    #[tokio::test]
    async fn an_archive_is_what_is_in_it() {
        let kinds = Kinds::new();
        let types = "[Content_Types].xml";
        for (files, is) in [
            (
                vec![types, "xl/workbook.xml", "xl/sharedStrings.xml"],
                XLSX.name,
            ),
            (vec![types, "PPT/Presentation.xml"], PPTX.name),
            (vec![types, "word/document.xml"], DOCX.name),
            (
                vec![types, "word/document.xml", "word/vbaProject.bin"],
                DOCM.name,
            ),
            (
                vec![types, "xl/workbook.xml", "xl/VBAPROJECT.BIN"],
                XLSM.name,
            ),
            (vec![types, "xl/workbook.bin"], ZIP),
            (
                vec![types, "ppt/presentation.xml", "ppt/vbaProject.bin"],
                PPTM.name,
            ),
            (vec!["xl/workbook.xml"], ZIP),
            (vec![types, "xl/workbook.xml", "xl/workbook.xml"], ZIP),
            (vec!["readme.txt"], ZIP),
        ] {
            assert_eq!(told(&kinds, archive(&files)).await, is, "{files:?}");
        }
        // A remark at the end, one with the end of another archive in it, and an archive that is cut off.
        let mut remark = archive(&[types, "xl/workbook.xml"]);
        let long = remark.len();
        let other = archive(&["a"]);
        remark[long - 2..].copy_from_slice(&u16::try_from(other.len()).unwrap().to_le_bytes());
        remark.extend_from_slice(&other);
        // The last end that goes to the end is the one: read as others read it, it is what stands behind.
        assert_eq!(told(&kinds, remark).await, ZIP);
        let mut cut = archive(&[types, "xl/workbook.xml"]);
        cut.truncate(cut.len() - 30);
        assert_eq!(told(&kinds, cut).await, ZIP);
        assert_eq!(told(&kinds, b"PK\x03\x04".to_vec()).await, ZIP);
    }

    #[tokio::test]
    async fn a_module_adds_what_it_knows() {
        let mut kinds = Kinds::new();
        kinds.add(&[
            begins("application/x-old-office", &[(0, b"\xD0\xCF\x11\xE0")]),
            // Begins as an archive, and says more.
            begins(
                "application/vnd.oasis.opendocument.text",
                &[(30, b"mimetypeapplication/vnd.oasis.opendocument.text")],
            ),
            FileType {
                name: "application/x-parcels",
                told: Told::Holds(|names| names.contains(&"parcels.json")),
            },
            FileType {
                name: "text/csv",
                told: Told::By(|head| {
                    std::str::from_utf8(head).is_ok_and(|text| text.contains(','))
                }),
            },
        ]);
        let mut open = b"PK\x03\x04".to_vec();
        open.extend_from_slice(&[0; 26]);
        open.extend_from_slice(b"mimetypeapplication/vnd.oasis.opendocument.text");
        for (bytes, is) in [
            (b"\xD0\xCF\x11\xE0\xA1".to_vec(), "application/x-old-office"),
            (open, "application/vnd.oasis.opendocument.text"),
            (archive(&["parcels.json"]), "application/x-parcels"),
            (archive(&["other.json"]), ZIP),
            (b"a,b\n1,2".to_vec(), "text/csv"),
            (b"%PDF-1.7,".to_vec(), "application/pdf"),
            (b"nothing".to_vec(), NONE),
        ] {
            assert_eq!(told(&kinds, bytes).await, is);
        }
        assert!(kinds.names().contains(&"application/x-parcels"));
    }

    #[test]
    fn what_a_page_would_run_is_never_kept() {
        for name in [
            "text/html",
            "image/svg+xml",
            "application/xhtml+xml",
            "application/xml",
            "text/xml",
            "text/javascript",
            "application/x-javascript",
            "csv",
            "text/csv; charset=x",
            "Text/HTML",
        ] {
            assert!(runs(name), "{name}");
        }
        for name in [
            XLSX.name,
            "text/csv",
            "application/vnd.ms-excel",
            "application/pdf",
        ] {
            assert!(!runs(name), "{name}");
        }
    }
}
