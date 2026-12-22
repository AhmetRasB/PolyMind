use std::path::{Path, PathBuf};

use base64::Engine;

use crate::spec::ImageSource;
use crate::{ArtifactError, RenderOptions, Result};

/// Decoded raster image (PNG / JPEG) plus its natural size.
#[derive(Debug, Clone)]
pub struct LoadedImage {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub format: ImgFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImgFormat {
    Png,
    Jpeg,
}

impl ImgFormat {
    pub fn ext(self) -> &'static str {
        match self {
            ImgFormat::Png => "png",
            ImgFormat::Jpeg => "jpeg",
        }
    }
    pub fn mime(self) -> &'static str {
        match self {
            ImgFormat::Png => "image/png",
            ImgFormat::Jpeg => "image/jpeg",
        }
    }
}

const MAX_IMAGE_BYTES: usize = 25 * 1024 * 1024;
/// Decoded-size guard: a tiny PNG can declare huge dimensions (decompression bomb). The PDF
/// renderer decodes to RGBA, so cap the pixel count (about 400 MB of RGBA at the limit).
const MAX_IMAGE_PIXELS: u64 = 100_000_000;

pub fn load_image(src: &ImageSource, opts: &RenderOptions) -> Result<LoadedImage> {
    let bytes = match (&src.base64, &src.path) {
        (Some(b), _) => decode_base64(b)?,
        (None, Some(p)) => read_inside(opts, p)?,
        (None, None) => return Err(ArtifactError::Invalid("image needs `base64` or `path`".into())),
    };
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(ArtifactError::Invalid("image larger than 25 MB".into()));
    }
    let format = match image::guess_format(&bytes) {
        Ok(image::ImageFormat::Png) => ImgFormat::Png,
        Ok(image::ImageFormat::Jpeg) => ImgFormat::Jpeg,
        _ => return Err(ArtifactError::Invalid("only PNG and JPEG images are supported".into())),
    };
    let (width, height) = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| ArtifactError::Invalid(format!("image: {e}")))?
        .into_dimensions()
        .map_err(|e| ArtifactError::Invalid(format!("image: {e}")))?;
    if width == 0 || height == 0 {
        return Err(ArtifactError::Invalid("empty image".into()));
    }
    if width as u64 * height as u64 > MAX_IMAGE_PIXELS {
        return Err(ArtifactError::Invalid(format!("image too large ({width}x{height} pixels)")));
    }
    Ok(LoadedImage { bytes, width, height, format })
}

pub fn decode_base64(s: &str) -> Result<Vec<u8>> {
    let s = match s.find("base64,") {
        Some(i) if s.starts_with("data:") => &s[i + 7..],
        _ => s,
    };
    let cleaned: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(cleaned.as_bytes()))
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(cleaned.as_bytes()))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(cleaned.as_bytes()))
        .map_err(|e| ArtifactError::Invalid(format!("invalid base64: {e}")))
}

/// Read a file that must live inside `opts.base_dir`.
pub fn read_inside(opts: &RenderOptions, rel: &str) -> Result<Vec<u8>> {
    let base = opts
        .base_dir
        .as_ref()
        .ok_or_else(|| ArtifactError::Invalid("file paths are not allowed here; pass base64".into()))?;
    let p = resolve_inside(base, rel)?;
    std::fs::read(&p).map_err(|e| ArtifactError::Io(format!("{}: {e}", p.display())))
}

pub fn resolve_inside(base: &Path, rel: &str) -> Result<PathBuf> {
    let base_c = base
        .canonicalize()
        .map_err(|e| ArtifactError::Io(format!("{}: {e}", base.display())))?;
    let cand = Path::new(rel);
    let joined = if cand.is_absolute() { cand.to_path_buf() } else { base_c.join(cand) };
    let c = joined
        .canonicalize()
        .map_err(|e| ArtifactError::Io(format!("{}: {e}", joined.display())))?;
    if !c.starts_with(&base_c) {
        return Err(ArtifactError::Invalid(format!("path `{rel}` is outside the project directory")));
    }
    Ok(c)
}

/// Make a safe single-component file name (keeps Unicode letters, e.g. Turkish).
pub fn sanitize_filename(raw: &str, fallback: &str, ext: &str) -> String {
    format!("{}.{ext}", sanitize_stem(raw, fallback, ext))
}

fn sanitize_stem(raw: &str, fallback: &str, ext: &str) -> String {
    let mut stem = raw.trim().to_string();
    // strip a known extension the model may have added (byte-wise ASCII compare: lowercasing
    // non-ASCII text can change its byte length, so never index the original with it)
    let dot = format!(".{ext}");
    if stem.len() >= dot.len()
        && stem.is_char_boundary(stem.len() - dot.len())
        && stem[stem.len() - dot.len()..].eq_ignore_ascii_case(&dot)
    {
        stem.truncate(stem.len() - dot.len());
    }
    let mut out: String = stem
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    out = out.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
    // Windows device names are reserved with any extension too (`con.backup.docx`).
    let reserved = ["CON", "PRN", "AUX", "NUL"];
    let up = out.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let is_dev = reserved.contains(&up.as_str())
        || (up.len() == 4 && (up.starts_with("COM") || up.starts_with("LPT")) && up.as_bytes()[3].is_ascii_digit());
    if out.is_empty() || is_dev {
        out = if fallback.trim().is_empty() { "document".into() } else { sanitize_stem(fallback, "document", ext) };
    }
    // File systems cap a name at 255 bytes (UTF-8 on macOS / Linux), and ` (12).docx` is
    // appended later: cap by characters and by bytes, so 100 emoji or CJK characters still fit.
    if out.chars().count() > 100 || out.len() > MAX_STEM_BYTES {
        let mut cut = String::new();
        for c in out.chars().take(100) {
            if cut.len() + c.len_utf8() > MAX_STEM_BYTES {
                break;
            }
            cut.push(c);
        }
        // Windows drops trailing dots / spaces, so a cut must not end in one either.
        out = cut.trim_end_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
        if out.is_empty() {
            out = "document".into();
        }
    }
    out
}

const MAX_STEM_BYTES: usize = 200;

/// `name.ext` -> `name (2).ext` ... first that does not exist.
pub fn unique_path(dir: &Path, file: &str) -> PathBuf {
    let p = dir.join(file);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match file.rfind('.') {
        Some(i) => (&file[..i], &file[i..]),
        None => (file, ""),
    };
    for n in 2..10_000 {
        let c = dir.join(format!("{stem} ({n}){ext}"));
        if !c.exists() {
            return c;
        }
    }
    dir.join(format!("{stem}-{}{ext}", uuid::Uuid::new_v4().simple()))
}

/// Write `bytes` to a fresh file named `file` (or `name (2).ext` ...) inside `dir`, never
/// overwriting: the file is created with `create_new`, so two concurrent renders with the same
/// name cannot clobber each other between the existence check and the write.
pub fn write_unique(dir: &Path, file: &str, bytes: &[u8]) -> Result<PathBuf> {
    use std::io::Write;
    for _ in 0..64 {
        let path = unique_path(dir, file);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(bytes).and_then(|_| f.sync_all()) {
                    drop(f);
                    let _ = std::fs::remove_file(&path);
                    return Err(ArtifactError::Io(format!("{}: {e}", path.display())));
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(ArtifactError::Io(format!("{}: {e}", path.display()))),
        }
    }
    Err(ArtifactError::Io(format!("{}: could not find a free file name", dir.join(file).display())))
}

pub fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            // XML 1.0 forbids most control characters
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            '\u{FFFE}' | '\u{FFFF}' => {}
            c => o.push(c),
        }
    }
    o
}

pub fn valid_hex_color(s: &str) -> Option<String> {
    let t = s.trim().trim_start_matches('#');
    if t.len() == 6 && t.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(t.to_uppercase())
    } else {
        None
    }
}

pub fn is_safe_url(u: &str) -> bool {
    let l = u.trim().to_lowercase();
    l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:")
}

/// Rewrite a zip package, replacing (or adding) one entry. Used to patch metadata parts.
pub fn zip_replace(bytes: &[u8], name: &str, content: &[u8]) -> Result<Vec<u8>> {
    use std::io::{Cursor, Read, Write};
    let mut src = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| ArtifactError::Render(format!("zip: {e}")))?;
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut replaced = false;
    for i in 0..src.len() {
        let mut f = src.by_index(i).map_err(|e| ArtifactError::Render(format!("zip: {e}")))?;
        let fname = f.name().map_err(|e| ArtifactError::Render(format!("zip: {e}")))?.to_string();
        if f.is_dir() {
            continue;
        }
        out.start_file(&fname, opts).map_err(|e| ArtifactError::Render(format!("zip: {e}")))?;
        if fname == name {
            out.write_all(content).map_err(|e| ArtifactError::Render(e.to_string()))?;
            replaced = true;
        } else {
            let mut buf = Vec::new();
            f.read_to_end(&mut buf).map_err(|e| ArtifactError::Render(e.to_string()))?;
            out.write_all(&buf).map_err(|e| ArtifactError::Render(e.to_string()))?;
        }
    }
    if !replaced {
        out.start_file(name, opts).map_err(|e| ArtifactError::Render(format!("zip: {e}")))?;
        out.write_all(content).map_err(|e| ArtifactError::Render(e.to_string()))?;
    }
    Ok(out.finish().map_err(|e| ArtifactError::Render(format!("zip: {e}")))?.into_inner())
}

/// Dublin-core `docProps/core.xml` shared by DOCX / PPTX patches.
pub fn core_props_xml(title: &str, author: &str, lang: &str) -> String {
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" \
xmlns:dcmitype=\"http://purl.org/dc/dcmitype/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">\
<dc:title>{}</dc:title><dc:creator>{}</dc:creator><cp:lastModifiedBy>{}</cp:lastModifiedBy>\
<dc:language>{}</dc:language>\
<dcterms:created xsi:type=\"dcterms:W3CDTF\">{now}</dcterms:created>\
<dcterms:modified xsi:type=\"dcterms:W3CDTF\">{now}</dcterms:modified></cp:coreProperties>",
        xml_escape(title),
        xml_escape(author),
        xml_escape(author),
        xml_escape(lang)
    )
}
