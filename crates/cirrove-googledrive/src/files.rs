use super::*;
use async_trait::async_trait;
use cirrove_core::{
    CancellationToken, CollectionInfo, Cursor, DirectoryPage, Node, NodeKind, Priority,
    ReadProvider, RemoteRef,
    reads::{ReadIdentity, ReadSession, ReadWindowSink},
};
use serde::Deserialize;

pub(super) const FIELDS: &str = "id,name,mimeType,parents,size,version,headRevisionId,sha256Checksum,modifiedTime,trashed,driveId,capabilities(canDownload),shortcutDetails(targetId,targetMimeType,targetResourceKey)";
pub(super) const FOLDER: &str = "application/vnd.google-apps.folder";
pub(super) const SHORTCUT: &str = "application/vnd.google-apps.shortcut";
const NATIVE_DOCUMENT: &str = "application/vnd.google-apps.document";
const NATIVE_SPREADSHEET: &str = "application/vnd.google-apps.spreadsheet";
const NATIVE_PRESENTATION: &str = "application/vnd.google-apps.presentation";
pub(super) const NATIVE_DRAWING: &str = "application/vnd.google-apps.drawing";
const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const PPTX: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
const PDF: &str = "application/pdf";
const ODT: &str = "application/vnd.oasis.opendocument.text";
const ODS: &str = "application/vnd.oasis.opendocument.spreadsheet";
const ODP: &str = "application/vnd.oasis.opendocument.presentation";
const NATIVE_EXPORT_TIMEOUT: Duration = Duration::from_secs(360);
const MAX_NATIVE_EXPORT_BYTES: usize = 64 * 1024 * 1024;
const MAX_NATIVE_EXPORT_CACHE_BYTES: usize = 96 * 1024 * 1024;
const EXPORT_DOCX_PREFIX: &str = "cirrove_export_docx_";
const EXPORT_XLSX_PREFIX: &str = "cirrove_export_xlsx_";
const EXPORT_DOCUMENT_PDF_PREFIX: &str = "cirrove_export_document_pdf_";
const EXPORT_SPREADSHEET_PDF_PREFIX: &str = "cirrove_export_spreadsheet_pdf_";
const EXPORT_ODT_PREFIX: &str = "cirrove_export_odt_";
const EXPORT_ODS_PREFIX: &str = "cirrove_export_ods_";
const EXPORT_PPTX_PREFIX: &str = "cirrove_export_pptx_";
const EXPORT_PRESENTATION_PDF_PREFIX: &str = "cirrove_export_presentation_pdf_";
const EXPORT_ODP_PREFIX: &str = "cirrove_export_odp_";
const NATIVE_LINK_PREFIX: &str = "cirrove_native_link_";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NativeKind {
    Document,
    Spreadsheet,
    Presentation,
    Drawing,
}

impl NativeKind {
    const ALL: [Self; 4] = [
        Self::Document,
        Self::Spreadsheet,
        Self::Presentation,
        Self::Drawing,
    ];

    fn from_mime(mime: &str) -> Option<Self> {
        match mime {
            NATIVE_DOCUMENT => Some(Self::Document),
            NATIVE_SPREADSHEET => Some(Self::Spreadsheet),
            NATIVE_PRESENTATION => Some(Self::Presentation),
            NATIVE_DRAWING => Some(Self::Drawing),
            _ => None,
        }
    }

    fn package_extension(self) -> &'static str {
        match self {
            Self::Document => ".gdoc",
            Self::Spreadsheet => ".gsheet",
            Self::Presentation => ".gslides",
            Self::Drawing => ".gdraw",
        }
    }

    fn version_prefix(self) -> &'static str {
        match self {
            Self::Document => "google-native-document:",
            Self::Spreadsheet => "google-native-spreadsheet:",
            Self::Presentation => "google-native-presentation:",
            Self::Drawing => "google-native-drawing:",
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    fn primary_format(self) -> NativeFormat {
        match self {
            Self::Document => NativeFormat::Docx,
            Self::Spreadsheet => NativeFormat::Xlsx,
            Self::Presentation => NativeFormat::Pptx,
            Self::Drawing => NativeFormat::Svg,
        }
    }

    fn formats(self) -> [NativeFormat; 3] {
        match self {
            Self::Document => [
                NativeFormat::Docx,
                NativeFormat::PdfDocument,
                NativeFormat::Odt,
            ],
            Self::Spreadsheet => [
                NativeFormat::Xlsx,
                NativeFormat::PdfSpreadsheet,
                NativeFormat::Ods,
            ],
            Self::Presentation => [
                NativeFormat::Pptx,
                NativeFormat::PdfPresentation,
                NativeFormat::Odp,
            ],
            Self::Drawing => [
                NativeFormat::Svg,
                NativeFormat::Png,
                NativeFormat::PdfDrawing,
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NativeFormat {
    Docx,
    PdfDocument,
    Odt,
    Xlsx,
    PdfSpreadsheet,
    Ods,
    Pptx,
    PdfPresentation,
    Odp,
    Svg,
    Png,
    PdfDrawing,
}

impl NativeFormat {
    const ALL: [Self; 12] = [
        Self::Docx,
        Self::PdfDocument,
        Self::Odt,
        Self::Xlsx,
        Self::PdfSpreadsheet,
        Self::Ods,
        Self::Pptx,
        Self::PdfPresentation,
        Self::Odp,
        Self::Svg,
        Self::Png,
        Self::PdfDrawing,
    ];

    fn folder(self, source: &Node, version: &str) -> Node {
        Node {
            id: format!("{}{}", self.folder_id_prefix(), source.id),
            parent_id: Some(source.id.clone()),
            name: self.folder_name().into(),
            kind: NodeKind::Folder,
            size: 0,
            modified_unix: source.modified_unix,
            etag: None,
            content_version: Some(format!("{}{version}", self.folder_version_prefix())),
            target: None,
            package: true,
        }
    }

    fn from_folder_id(id: &str) -> Option<(Self, &str)> {
        Self::ALL.into_iter().find_map(|format| {
            let source_id = id.strip_prefix(format.folder_id_prefix())?;
            valid_id(source_id).ok()?;
            Some((format, source_id))
        })
    }

    fn kind(self) -> NativeKind {
        match self {
            Self::Docx | Self::PdfDocument | Self::Odt => NativeKind::Document,
            Self::Xlsx | Self::PdfSpreadsheet | Self::Ods => NativeKind::Spreadsheet,
            Self::Pptx | Self::PdfPresentation | Self::Odp => NativeKind::Presentation,
            Self::Svg | Self::Png | Self::PdfDrawing => NativeKind::Drawing,
        }
    }

    fn export_mime(self) -> &'static str {
        match self {
            Self::Docx => DOCX,
            Self::PdfDocument | Self::PdfSpreadsheet | Self::PdfPresentation | Self::PdfDrawing => {
                PDF
            }
            Self::Odt => ODT,
            Self::Xlsx => XLSX,
            Self::Ods => ODS,
            Self::Pptx => PPTX,
            Self::Odp => ODP,
            Self::Svg => "image/svg+xml",
            Self::Png => "image/png",
        }
    }

    fn export_name(self) -> &'static str {
        match self {
            Self::Docx => "Document.docx",
            Self::PdfDocument => "Document.pdf",
            Self::Odt => "Document.odt",
            Self::Xlsx => "Spreadsheet.xlsx",
            Self::PdfSpreadsheet => "Spreadsheet.pdf",
            Self::Ods => "Spreadsheet.ods",
            Self::Pptx => "Presentation.pptx",
            Self::PdfPresentation => "Presentation.pdf",
            Self::Odp => "Presentation.odp",
            Self::Svg => "Drawing.svg",
            Self::Png => "Drawing.png",
            Self::PdfDrawing => "Drawing.pdf",
        }
    }

    fn export_version_prefix(self) -> &'static str {
        match self {
            Self::Docx => "google-export-docx:",
            Self::PdfDocument => "google-export-document-pdf:",
            Self::Odt => "google-export-odt:",
            Self::Xlsx => "google-export-xlsx:",
            Self::PdfSpreadsheet => "google-export-spreadsheet-pdf:",
            Self::Ods => "google-export-ods:",
            Self::Pptx => "google-export-pptx:",
            Self::PdfPresentation => "google-export-presentation-pdf:",
            Self::Odp => "google-export-odp:",
            Self::Svg => "google-export-svg:",
            Self::Png => "google-export-png:",
            Self::PdfDrawing => "google-export-drawing-pdf:",
        }
    }

    fn export_id_prefix(self) -> &'static str {
        match self {
            Self::Docx => EXPORT_DOCX_PREFIX,
            Self::PdfDocument => EXPORT_DOCUMENT_PDF_PREFIX,
            Self::Odt => EXPORT_ODT_PREFIX,
            Self::Xlsx => EXPORT_XLSX_PREFIX,
            Self::PdfSpreadsheet => EXPORT_SPREADSHEET_PDF_PREFIX,
            Self::Ods => EXPORT_ODS_PREFIX,
            Self::Pptx => EXPORT_PPTX_PREFIX,
            Self::PdfPresentation => EXPORT_PRESENTATION_PDF_PREFIX,
            Self::Odp => EXPORT_ODP_PREFIX,
            Self::Svg => "cirrove_export_svg_",
            Self::Png => "cirrove_export_png_",
            Self::PdfDrawing => "cirrove_export_drawing_pdf_",
        }
    }

    fn folder_name(self) -> &'static str {
        match self {
            Self::Docx => "DOCX",
            Self::PdfDocument | Self::PdfSpreadsheet | Self::PdfPresentation | Self::PdfDrawing => {
                "PDF"
            }
            Self::Odt => "ODT",
            Self::Xlsx => "XLSX",
            Self::Ods => "ODS",
            Self::Pptx => "PPTX",
            Self::Odp => "ODP",
            Self::Svg => "SVG",
            Self::Png => "PNG",
        }
    }

    fn folder_id_prefix(self) -> &'static str {
        match self {
            Self::Docx => "cirrove_format_docx_",
            Self::PdfDocument => "cirrove_format_document_pdf_",
            Self::Odt => "cirrove_format_odt_",
            Self::Xlsx => "cirrove_format_xlsx_",
            Self::PdfSpreadsheet => "cirrove_format_spreadsheet_pdf_",
            Self::Ods => "cirrove_format_ods_",
            Self::Pptx => "cirrove_format_pptx_",
            Self::PdfPresentation => "cirrove_format_presentation_pdf_",
            Self::Odp => "cirrove_format_odp_",
            Self::Svg => "cirrove_format_svg_",
            Self::Png => "cirrove_format_png_",
            Self::PdfDrawing => "cirrove_format_drawing_pdf_",
        }
    }

    fn folder_version_prefix(self) -> &'static str {
        match self {
            Self::Docx => "google-format-docx:",
            Self::PdfDocument => "google-format-document-pdf:",
            Self::Odt => "google-format-odt:",
            Self::Xlsx => "google-format-xlsx:",
            Self::PdfSpreadsheet => "google-format-spreadsheet-pdf:",
            Self::Ods => "google-format-ods:",
            Self::Pptx => "google-format-pptx:",
            Self::PdfPresentation => "google-format-presentation-pdf:",
            Self::Odp => "google-format-odp:",
            Self::Svg => "google-format-svg:",
            Self::Png => "google-format-png:",
            Self::PdfDrawing => "google-format-drawing-pdf:",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct File {
    pub id: String,
    pub(super) name: String,
    pub(super) mime_type: String,
    #[serde(default)]
    pub(super) parents: Vec<String>,
    pub(super) size: Option<String>,
    pub(super) version: Option<String>,
    pub(super) head_revision_id: Option<String>,
    pub(super) sha256_checksum: Option<String>,
    modified_time: Option<String>,
    #[serde(default)]
    pub trashed: bool,
    pub drive_id: Option<String>,
    capabilities: Option<Capabilities>,
    #[serde(default, deserialize_with = "shortcut_details")]
    shortcut_details: Option<Shortcut>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Capabilities {
    can_download: Option<bool>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Shortcut {
    target_id: String,
    target_mime_type: String,
    target_resource_key: Option<String>,
}

// Do not let an incomplete or ill-typed shortcut invalidate the enclosing
// page. Only the nested target metadata is optional, never the source ID.
fn shortcut_details<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Shortcut>, D::Error> {
    let details = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(details).ok())
}

impl File {
    pub(super) fn unavailable_shortcut(&self) -> bool {
        self.mime_type == SHORTCUT
            && self.shortcut_details.as_ref().is_none_or(|target| {
                valid_id(&target.target_id).is_err()
                    || target.target_id == self.id
                    || target.target_id.starts_with("cirrove_")
                    || target.target_mime_type.trim().is_empty()
                    || matches!(
                        target.target_mime_type.as_str(),
                        SHORTCUT | "application/vnd.google-apps.drive-sdk"
                    )
            })
    }

    pub(super) fn node(&self, collection: &str) -> Result<Node, ProviderError> {
        valid_id(&self.id)?;
        if self.trashed || self.unavailable_shortcut() {
            return Err(ProviderError::NotFound);
        }
        if self.drive_id.as_deref().is_some_and(|id| id != collection) {
            return Err(ProviderError::Permission);
        }
        if self.parents.len() > 1 {
            return Err(ProviderError::Protocol("multiple Google parents"));
        }
        for parent in &self.parents {
            valid_id(parent)?;
        }
        let version = self
            .version
            .as_deref()
            .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            .ok_or(ProviderError::Protocol("missing Google file version"))?;
        let native = NativeKind::from_mime(&self.mime_type);
        let link = document_link(&self.id, &self.mime_type);
        let (kind, size, target) = if self.mime_type == FOLDER || native.is_some() {
            (NodeKind::Folder, 0, None)
        } else if self.mime_type == SHORTCUT {
            let shortcut = self
                .shortcut_details
                .as_ref()
                .ok_or(ProviderError::Protocol("missing shortcut target"))?;
            valid_id(&shortcut.target_id)?;
            // Resource-key links need a transport capability not carried by RemoteRef.
            // Keep them as browser links rather than dropping the key or persisting it.
            if shortcut.target_resource_key.is_some() {
                return self.browser_link_node(version, collection);
            }
            (
                NodeKind::Shortcut,
                0,
                Some(Box::new(RemoteRef {
                    collection: collection.into(),
                    item: shortcut.target_id.clone(),
                    kind: Some(
                        if shortcut.target_mime_type == FOLDER
                            || NativeKind::from_mime(&shortcut.target_mime_type).is_some()
                        {
                            NodeKind::Folder
                        } else {
                            NodeKind::File
                        },
                    ),
                })),
            )
        } else if let Some(ref bytes) = link {
            (NodeKind::File, bytes.len() as u64, None)
        } else {
            let size = self
                .size
                .as_deref()
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or(ProviderError::Protocol("missing Google file size"))?;
            (NodeKind::File, size, None)
        };
        let content_version = if let Some(native) = native {
            format!("{}{version}", native.version_prefix())
        } else if self.mime_type != FOLDER && self.mime_type != SHORTCUT && link.is_none() {
            let revision = self
                .head_revision_id
                .as_deref()
                .filter(|revision| !revision.is_empty() && revision.len() <= MAX_TOKEN_BYTES)
                .ok_or(ProviderError::Protocol(
                    "missing Google binary head revision",
                ))?;
            format!("google-revision:{revision}")
        } else {
            format!("google-version:{version}")
        };
        Ok(Node {
            id: self.id.clone(),
            parent_id: self.parents.first().cloned(),
            name: native.map_or_else(
                || projected_name(&self.name, &self.id, link.is_some()),
                |kind| {
                    projected_name_with_extension(&self.name, &self.id, kind.package_extension())
                },
            ),
            kind,
            size,
            modified_unix: self
                .modified_time
                .as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map_or(0, |t| t.timestamp().max(0) as u64),
            etag: (link.is_none() && self.mime_type != SHORTCUT)
                .then(|| version_precondition(version)),
            content_version: Some(content_version),
            target,
            package: native.is_some(),
        })
    }
    fn browser_link_node(&self, version: &str, _collection: &str) -> Result<Node, ProviderError> {
        Ok(Node {
            id: self.id.clone(),
            parent_id: self.parents.first().cloned(),
            name: projected_name(&self.name, &self.id, true),
            kind: NodeKind::File,
            size: browser_link(&self.id).len() as u64,
            modified_unix: 0,
            etag: None,
            content_version: Some(format!("google-version:{version}")),
            target: None,
            package: false,
        })
    }
    fn local_content(&self) -> Option<Vec<u8>> {
        if self.mime_type == SHORTCUT
            && self
                .shortcut_details
                .as_ref()
                .is_some_and(|s| s.target_resource_key.is_some())
        {
            Some(browser_link(&self.id))
        } else {
            document_link(&self.id, &self.mime_type)
        }
    }
}
fn browser_link(id: &str) -> Vec<u8> {
    format!("[InternetShortcut]\nURL=https://drive.google.com/open?id={id}\n").into_bytes()
}
fn document_link(id: &str, mime: &str) -> Option<Vec<u8>> {
    (mime.starts_with("application/vnd.google-apps.")
        && mime != FOLDER
        && mime != SHORTCUT
        && NativeKind::from_mime(mime).is_none())
    .then(|| browser_link(id))
}
/// Stable, page-independent names. Drive permits duplicate sibling names and '/'.
/// The full ID disambiguates even duplicates split across pages; extensions remain
/// at the end. No enumeration-order winner or truncated-ID collision is possible.
pub(super) fn projected_name(name: &str, id: &str, link: bool) -> String {
    let escaped = name
        .replace('%', "%25")
        .replace('/', "%2F")
        .replace('\0', "%00");
    let (stem, extension) = if link {
        (escaped.as_str(), ".url".to_owned())
    } else if let Some((stem, ext)) = escaped.rsplit_once('.') {
        if !stem.is_empty() && ext.len() <= 20 {
            (stem, format!(".{ext}"))
        } else {
            (escaped.as_str(), String::new())
        }
    } else {
        (escaped.as_str(), String::new())
    };
    let suffix = format!(" [{id}]{extension}");
    let mut end = stem.len().min(255 - suffix.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{suffix}", &stem[..end])
}

fn projected_name_with_extension(name: &str, id: &str, extension: &str) -> String {
    let escaped = name
        .replace('%', "%25")
        .replace('/', "%2F")
        .replace('\0', "%00");
    let suffix = format!(" [{id}]{extension}");
    let mut end = escaped.len().min(255 - suffix.len());
    while !escaped.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{suffix}", &escaped[..end])
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FileList {
    #[serde(default)]
    pub files: Vec<File>,
    pub next_page_token: Option<String>,
    #[serde(default)]
    pub incomplete_search: bool,
}
#[derive(serde::Serialize, Deserialize)]
struct DirectoryCursor {
    scope: Scope,
    parent: String,
    token: String,
}
impl GoogleDrive {
    pub async fn root(&self, cancel: &CancellationToken) -> Result<Node, ProviderError> {
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                let file = self.file(if self.shared_drive { &self.collection } else { "root" }).await?;
                if file.mime_type != FOLDER || !file.parents.is_empty() ||
                    (self.shared_drive && (file.id != self.collection || !self.accepts_file(&file))) {
                    return Err(ProviderError::Protocol("invalid Google root"));
                }
                file.node(&file.id)
            } => result,
        }
    }
    pub async fn collection(
        &self,
        cancel: &CancellationToken,
    ) -> Result<CollectionInfo, ProviderError> {
        let root = self.root(cancel).await?;
        Ok(CollectionInfo {
            id: root.id,
            name: "My Drive".into(),
            drive_type: "my_drive".into(),
            web_url: "https://drive.google.com/drive/my-drive".into(),
        })
    }
    /// List selectable collections without joining their identities or feeds.
    pub async fn collections(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<CollectionInfo>, ProviderError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SharedDrive {
            id: String,
            name: String,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Page {
            #[serde(default)]
            drives: Vec<SharedDrive>,
            next_page_token: Option<String>,
        }

        let mut collections = vec![self.collection(cancel).await?];
        let mut token: Option<String> = None;
        for _ in 0..100 {
            let mut url = self.url(&["drives"])?;
            url.query_pairs_mut().extend_pairs([
                ("pageSize", "100"),
                ("fields", "nextPageToken,drives(id,name)"),
            ]);
            if let Some(current) = token.as_deref() {
                url.query_pairs_mut().append_pair("pageToken", current);
            }
            let page: Page = tokio::select! { biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                result = async {
                    let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                    self.json(url).await
                } => result?,
            };
            for drive in page.drives {
                valid_id(&drive.id)?;
                if drive.name.is_empty()
                    || drive.name.len() > 4096
                    || collections.iter().any(|c| c.id == drive.id)
                {
                    return Err(ProviderError::Protocol("invalid shared-drive listing"));
                }
                collections.push(CollectionInfo {
                    web_url: format!("https://drive.google.com/drive/u/0/folders/{}", drive.id),
                    id: drive.id,
                    name: drive.name,
                    drive_type: "shared_drive".into(),
                });
            }
            match page.next_page_token {
                Some(next) => {
                    valid_token(&next)?;
                    if token.as_deref() == Some(next.as_str()) {
                        return Err(ProviderError::Protocol("repeated Google drive token"));
                    }
                    token = Some(next);
                }
                None => return Ok(collections),
            }
        }
        Err(ProviderError::Protocol("too many Google drive pages"))
    }
    pub(super) async fn file(&self, id: &str) -> Result<File, ProviderError> {
        valid_id(id)?;
        let mut url = self.url(&["files", id])?;
        url.query_pairs_mut().append_pair("fields", FIELDS);
        let file: File = self.json(url).await?;
        if id != "root" && file.id != id {
            return Err(ProviderError::Protocol("Google returned a different item"));
        }
        if !self.accepts_file(&file) {
            return Err(ProviderError::Permission);
        }
        Ok(file)
    }
    pub(super) async fn list_files(
        &self,
        parent: Option<&str>,
        token: Option<&str>,
    ) -> Result<FileList, ProviderError> {
        let mut url = self.url(&["files"])?;
        let query = if let Some(parent) = parent {
            valid_id(parent)?;
            format!("'{parent}' in parents and trashed = false")
        } else {
            "trashed = false".into()
        };
        url.query_pairs_mut().extend_pairs([
            ("q", query.as_str()),
            ("spaces", "drive"),
            ("corpora", if self.shared_drive { "drive" } else { "user" }),
            ("pageSize", "1000"),
            (
                "fields",
                &format!("nextPageToken,incompleteSearch,files({FIELDS})"),
            ),
            (
                "includeItemsFromAllDrives",
                if self.shared_drive { "true" } else { "false" },
            ),
        ]);
        if self.shared_drive {
            url.query_pairs_mut()
                .append_pair("driveId", &self.collection);
        }
        if let Some(token) = token {
            valid_token(token)?;
            url.query_pairs_mut().append_pair("pageToken", token);
        }
        let page: FileList = self.json(url).await?;
        if page.incomplete_search {
            return Err(ProviderError::Protocol(
                "Google directory search incomplete",
            ));
        }
        if let Some(next) = &page.next_page_token {
            valid_token(next)?;
            if Some(next.as_str()) == token {
                return Err(ProviderError::Protocol("repeated Google page token"));
            }
        }
        Ok(page)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn native_export_preflight(
        &self,
        cancel: &CancellationToken,
    ) -> Result<NativeExportPreflight, ProviderError> {
        use sha2::{Digest, Sha256};

        #[derive(Deserialize)]
        struct Revision {
            id: String,
        }
        #[derive(Deserialize)]
        struct Revisions {
            #[serde(default)]
            revisions: Vec<Revision>,
        }

        let mut token = None;
        let mut scanned_files = 0usize;
        let mut observations = Vec::new();
        for _ in 0..16 {
            let page = tokio::select! { biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                page = self.list_files(None, token.as_deref()) => page?,
            };
            for file in page.files {
                scanned_files = scanned_files
                    .checked_add(1)
                    .ok_or(ProviderError::Protocol("Google preflight count overflow"))?;
                let (kind, native_kind) = match file.mime_type.as_str() {
                    NATIVE_DOCUMENT
                        if !observations
                            .iter()
                            .any(|seen: &NativeExportObservation| seen.kind == "document") =>
                    {
                        ("document", NativeKind::Document)
                    }
                    NATIVE_SPREADSHEET
                        if !observations
                            .iter()
                            .any(|seen: &NativeExportObservation| seen.kind == "spreadsheet") =>
                    {
                        ("spreadsheet", NativeKind::Spreadsheet)
                    }
                    _ => continue,
                };
                let version = file
                    .version
                    .as_deref()
                    .filter(|value| {
                        !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
                    })
                    .ok_or(ProviderError::Protocol("missing Google file version"))?
                    .to_owned();
                let metadata_size = file.size.as_deref().and_then(|size| size.parse().ok());
                let head_revision_available = file
                    .head_revision_id
                    .as_deref()
                    .is_some_and(|revision| !revision.is_empty());

                let mut revisions_url = self.url(&["files", &file.id, "revisions"])?;
                revisions_url
                    .query_pairs_mut()
                    .extend_pairs([("pageSize", "1"), ("fields", "revisions(id)")]);
                let revisions: Revisions = self.json(revisions_url).await?;
                let listed_revision_available = revisions
                    .revisions
                    .first()
                    .is_some_and(|revision| !revision.id.is_empty());

                let parent = file.node(&self.collection)?;
                if native_parent_version(&parent, native_kind)? != version {
                    return Err(ProviderError::Protocol(
                        "Google native package lost its metadata version",
                    ));
                }
                let exported = tokio::select! { biased;
                    _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                    result = async {
                        let _permit = self.budget.acquire(Priority::Content, cancel).await?;
                        self.materialize_native_export(&parent.id, &parent.id, native_kind.primary_format(), &version, parent.modified_unix).await
                    } => result?,
                };
                let export_node = &exported.node;
                let export = exported.bytes;
                let version_stable = true;
                let export_bytes = export_node.size;
                observations.push(NativeExportObservation {
                    kind,
                    metadata_size,
                    export_bytes,
                    export_sha256: hex::encode(Sha256::digest(export.as_ref())),
                    metadata_matches_export: metadata_size == Some(export_bytes),
                    version_stable,
                    head_revision_available,
                    listed_revision_available,
                });
                if observations.len() == 2 {
                    return Ok(NativeExportPreflight {
                        scanned_files,
                        observations,
                    });
                }
            }
            token = page.next_page_token;
            if token.is_none() {
                return Ok(NativeExportPreflight {
                    scanned_files,
                    observations,
                });
            }
        }
        Err(ProviderError::Protocol(
            "Google native export preflight exceeded its page bound",
        ))
    }
}

struct NativeExport {
    node: Node,
    bytes: Arc<[u8]>,
}

fn derived_representation_id(prefix: &str, source_id: &str) -> String {
    use sha2::{Digest, Sha256};

    format!(
        "{prefix}{}",
        hex::encode(Sha256::digest(source_id.as_bytes()))
    )
}

fn matches_format_source(id: &str, kind: Option<NativeKind>) -> bool {
    NativeFormat::from_folder_id(id).is_none_or(|(format, _)| Some(format.kind()) == kind)
}

pub(super) fn matches_source_mime(id: &str, mime: &str) -> bool {
    matches_format_source(id, NativeKind::from_mime(mime))
}

pub(super) fn native_package_mime(mime: &str) -> bool {
    NativeKind::from_mime(mime).is_some()
}

/// Generated children are local identities and must never be sent as Drive file IDs.
pub fn is_generated_representation_id(id: &str) -> bool {
    id.starts_with("cirrove_format_")
        || id.starts_with("cirrove_export_")
        || id.starts_with(NATIVE_LINK_PREFIX)
}

/// Format folders encode the source. Digest-based links and exports must be
/// resolved through their indexed parent by the caller before an ID-only lookup.
pub(super) fn lookup_source_id(id: &str) -> Result<&str, ProviderError> {
    let source = format_source_id(id).unwrap_or(id);
    valid_id(source)?;
    if is_generated_representation_id(source) {
        return Err(ProviderError::NotFound);
    }
    Ok(source)
}

pub(super) fn drawing_url(id: &str) -> String {
    format!("https://docs.google.com/drawings/d/{id}/edit")
}

/// Extract the Google document source ID from a generated format folder ID
/// (`cirrove_format_<fmt>_<source_id>`).
pub fn format_source_id(folder_id: &str) -> Option<&str> {
    NativeFormat::from_folder_id(folder_id).map(|(_, source_id)| source_id)
}

/// Producer identity for the generated `.url` browser link inside a native
/// Google document package (`cirrove_native_link_<sha256(source_id)>`).
pub fn derived_native_link_id(source_id: &str) -> String {
    derived_representation_id(NATIVE_LINK_PREFIX, source_id)
}

/// Validate a locally cached Google package, format folder, export child,
/// native `.url` link, or ordinary item against an expected numeric Drive
/// `version` using the exact producer identities and representation syntax.
pub fn matches_cached_sharing_version(node: &Node, target_id: &str, expected: &str) -> bool {
    let is_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let is_sha256_lower_hex = |s: &str| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    if valid_id(target_id).is_err() || target_id.starts_with("cirrove_") || !is_digits(expected) {
        return false;
    }
    if node.id.starts_with("cirrove_export_") {
        if node.package || node.kind != NodeKind::File || node.etag.is_some() {
            return false;
        }
        let Some(format) = NativeFormat::ALL
            .into_iter()
            .find(|format| node.id.starts_with(format.export_id_prefix()))
        else {
            return false;
        };
        if node.id != derived_representation_id(format.export_id_prefix(), target_id) {
            return false;
        }
        let expected_parent = format!("{}{target_id}", format.folder_id_prefix());
        if node.parent_id.as_deref() != Some(expected_parent.as_str()) {
            return false;
        }
        let Some(rest) = node
            .content_version
            .as_deref()
            .and_then(|cv| cv.strip_prefix(format.export_version_prefix()))
        else {
            return false;
        };
        let Some((ver, digest)) = rest.split_once(':') else {
            return false;
        };
        return is_digits(ver) && ver == expected && is_sha256_lower_hex(digest);
    }
    if node.id.starts_with("cirrove_format_") {
        if !node.package
            || node.kind != NodeKind::Folder
            || node.etag.is_some()
            || node.parent_id.as_deref() != Some(target_id)
        {
            return false;
        }
        let Some((format, source_id)) = NativeFormat::from_folder_id(&node.id) else {
            return false;
        };
        if source_id != target_id {
            return false;
        }
        let Some(ver) = node
            .content_version
            .as_deref()
            .and_then(|cv| cv.strip_prefix(format.folder_version_prefix()))
        else {
            return false;
        };
        return is_digits(ver) && ver == expected;
    }
    if node.id.starts_with(NATIVE_LINK_PREFIX) {
        return !node.package
            && node.kind == NodeKind::File
            && node.etag.is_none()
            && node.parent_id.as_deref() == Some(target_id)
            && node.id == derived_representation_id(NATIVE_LINK_PREFIX, target_id)
            && node.content_version.as_deref() == Some("google-native-link:v1");
    }
    if node.id != target_id || node.id.starts_with("cirrove_") {
        return false;
    }
    if node.package {
        if node.kind != NodeKind::Folder {
            return false;
        }
        let Some(ver_e) = node
            .etag
            .as_deref()
            .and_then(|tag| tag.strip_prefix("google-version:"))
        else {
            return false;
        };
        let Some(cv) = node.content_version.as_deref() else {
            return false;
        };
        let Some(ver_c) = NativeKind::ALL
            .into_iter()
            .find_map(|kind| cv.strip_prefix(kind.version_prefix()))
        else {
            return false;
        };
        return is_digits(ver_e) && is_digits(ver_c) && ver_e == expected && ver_c == expected;
    }

    let mut saw_matching_version = false;
    if let Some(tag) = node.etag.as_deref() {
        let Some(ver_e) = tag.strip_prefix("google-version:") else {
            return false;
        };
        if !is_digits(ver_e) || ver_e != expected {
            return false;
        }
        saw_matching_version = true;
    }
    if let Some(cv) = node.content_version.as_deref() {
        if let Some(ver_c) = cv.strip_prefix("google-version:") {
            if !is_digits(ver_c) || ver_c != expected {
                return false;
            }
            saw_matching_version = true;
        } else if let Some(rev) = cv.strip_prefix("google-revision:") {
            if !saw_matching_version || rev.is_empty() || rev.chars().any(char::is_control) {
                return false;
            }
        } else {
            return false;
        }
    }
    saw_matching_version
}

fn native_parent_version(parent: &Node, kind: NativeKind) -> Result<&str, ProviderError> {
    valid_id(&parent.id)?;
    if parent.kind != NodeKind::Folder || !parent.package || parent.target.is_some() {
        return Err(ProviderError::Protocol("invalid Google native package"));
    }
    parent
        .content_version
        .as_deref()
        .and_then(|version| version.strip_prefix(kind.version_prefix()))
        .filter(|version| !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit()))
        .ok_or(ProviderError::Protocol(
            "invalid Google native package version",
        ))
}

fn native_kind_from_parent(parent: &Node) -> Option<NativeKind> {
    let version = parent.content_version.as_deref()?;
    NativeKind::ALL
        .into_iter()
        .find(|kind| version.starts_with(kind.version_prefix()))
}

fn native_format_from_parent(parent: &Node) -> Option<(NativeFormat, &str, &str)> {
    if parent.kind != NodeKind::Folder || !parent.package || parent.target.is_some() {
        return None;
    }
    let (format, source_id) = NativeFormat::from_folder_id(&parent.id)?;
    if parent.parent_id.as_deref() != Some(source_id) || parent.name != format.folder_name() {
        return None;
    }
    let version = parent
        .content_version
        .as_deref()?
        .strip_prefix(format.folder_version_prefix())?;
    if version.is_empty() || !version.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((format, source_id, version))
}

impl GoogleDrive {
    async fn cached_native_export(&self, identity: &str) -> Option<Arc<[u8]>> {
        let cache = self.native_exports.lock().await;
        cache
            .iter()
            .find(|entry| entry.identity == identity)
            .map(|entry| entry.bytes.clone())
    }

    async fn remember_native_export(&self, identity: String, bytes: Arc<[u8]>) {
        let mut cache = self.native_exports.lock().await;
        cache.retain(|entry| entry.identity != identity);
        cache.push_front(super::NativeExportCacheEntry { identity, bytes });
        // These bytes are scratch space until the service stages them. Large
        // native exports must not make this adapter an unbounded memory cache.
        while cache.len() > 6
            || cache.iter().map(|entry| entry.bytes.len()).sum::<usize>()
                > MAX_NATIVE_EXPORT_CACHE_BYTES
        {
            cache.pop_back();
        }
    }

    async fn native_export_bytes(
        &self,
        source_id: &str,
        format: NativeFormat,
    ) -> Result<Arc<[u8]>, ProviderError> {
        // Preserve the established Docs and Sheets download path. Only an
        // explicit export size refusal warrants a second conversion request.
        if matches!(
            format.kind(),
            NativeKind::Presentation | NativeKind::Drawing
        ) {
            let mut url = self.url(&["files", source_id, "export"])?;
            url.query_pairs_mut()
                .append_pair("mimeType", format.export_mime());
            if let Some(response) = self.export_response(url).await? {
                return Self::export_body(response).await;
            }
        }
        #[derive(Deserialize)]
        struct DownloadResponse {
            #[serde(rename = "downloadUri")]
            download_uri: String,
        }
        #[derive(Deserialize)]
        struct Operation {
            name: String,
            #[serde(default)]
            done: bool,
            response: Option<DownloadResponse>,
            error: Option<serde_json::Value>,
        }

        let mut url = self.url(&["files", source_id, "download"])?;
        url.query_pairs_mut()
            .append_pair("mimeType", format.export_mime());
        let response = self.post(url).await?;
        let mut operation: Operation =
            serde_json::from_slice(&super::transport::body(response, 64 * 1024).await?)
                .map_err(|_| ProviderError::Protocol("invalid Google download operation"))?;
        for poll in 0..12 {
            if operation.done || operation.error.is_some() {
                break;
            }
            let parts: Vec<_> = operation.name.split('/').collect();
            if parts.len() != 2 || parts[0] != "operations" || parts[1].len() > 128 {
                return Err(ProviderError::Protocol("invalid Google operation identity"));
            }
            valid_id(parts[1])?;
            tokio::time::sleep(Duration::from_secs((1_u64 << poll.min(3)).min(10))).await;
            let response = self.response(self.url(&parts)?, None).await?;
            operation = serde_json::from_slice(&super::transport::body(response, 64 * 1024).await?)
                .map_err(|_| ProviderError::Protocol("invalid Google download operation"))?;
        }
        // The last permitted poll can also carry the terminal response.
        if operation.error.is_some() {
            return Err(ProviderError::Protocol("Google export failed"));
        }
        if !operation.done {
            return Err(ProviderError::Unavailable);
        }
        let uri = operation
            .response
            .ok_or(ProviderError::Protocol("Google export lacks download URI"))?
            .download_uri;
        let url =
            Url::parse(&uri).map_err(|_| ProviderError::Protocol("invalid Google download URI"))?;
        Self::export_body(self.download_response(url).await?).await
    }

    async fn export_body(response: reqwest::Response) -> Result<Arc<[u8]>, ProviderError> {
        if response.status() != reqwest::StatusCode::OK
            || response
                .headers()
                .contains_key(reqwest::header::CONTENT_RANGE)
        {
            return Err(ProviderError::Protocol("partial Google export"));
        }
        let bytes = super::transport::body(response, MAX_NATIVE_EXPORT_BYTES).await?;
        if bytes.is_empty() {
            return Err(ProviderError::Protocol("empty Google export"));
        }
        Ok(bytes.into())
    }

    async fn cached_native_materialization(
        &self,
        source_id: &str,
        parent_id: &str,
        format: NativeFormat,
        expected_version: &str,
        modified_unix: u64,
    ) -> Option<NativeExport> {
        let id = derived_representation_id(format.export_id_prefix(), source_id);
        let prefix = format!("{id}:{}{expected_version}:", format.export_version_prefix());
        let cache = self.native_exports.lock().await;
        let entry = cache
            .iter()
            .find(|entry| entry.identity.starts_with(&prefix))?;
        let digest = entry.identity.strip_prefix(&prefix)?;
        if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        Some(NativeExport {
            node: Node {
                id,
                parent_id: Some(parent_id.to_owned()),
                name: format.export_name().into(),
                kind: NodeKind::File,
                size: entry.bytes.len() as u64,
                modified_unix,
                etag: None,
                content_version: Some(format!(
                    "{}{expected_version}:{digest}",
                    format.export_version_prefix()
                )),
                target: None,
                package: false,
            },
            bytes: entry.bytes.clone(),
        })
    }

    async fn check_native_source(
        &self,
        source_id: &str,
        format: NativeFormat,
        version: &str,
    ) -> Result<(), ProviderError> {
        let file = self.file(source_id).await?;
        if file.trashed
            || file.id != source_id
            || NativeKind::from_mime(&file.mime_type) != Some(format.kind())
            || file.version.as_deref() != Some(version)
        {
            return Err(ProviderError::VersionChanged);
        }
        Ok(())
    }

    async fn materialize_native_export(
        &self,
        source_id: &str,
        parent_id: &str,
        format: NativeFormat,
        expected_version: &str,
        modified_unix: u64,
    ) -> Result<NativeExport, ProviderError> {
        use sha2::{Digest, Sha256};

        self.check_native_source(source_id, format, expected_version)
            .await?;
        let bytes = self.native_export_bytes(source_id, format).await?;
        self.check_native_source(source_id, format, expected_version)
            .await?;
        let digest = hex::encode(Sha256::digest(bytes.as_ref()));
        let id = derived_representation_id(format.export_id_prefix(), source_id);
        let content_version = format!(
            "{}{expected_version}:{digest}",
            format.export_version_prefix()
        );
        let node = Node {
            id: id.clone(),
            parent_id: Some(parent_id.to_owned()),
            name: format.export_name().into(),
            kind: NodeKind::File,
            size: bytes.len() as u64,
            modified_unix,
            etag: None,
            content_version: Some(content_version.clone()),
            target: None,
            package: false,
        };
        self.remember_native_export(format!("{id}:{content_version}"), bytes.clone())
            .await;
        Ok(NativeExport { node, bytes })
    }

    async fn native_package_children(
        &self,
        parent: &Node,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<DirectoryPage, ProviderError> {
        if cursor.is_some() {
            return Err(ProviderError::Protocol(
                "Google native package has no continuation",
            ));
        }
        let kind = native_kind_from_parent(parent).ok_or(ProviderError::Protocol(
            "unknown Google native package kind",
        ))?;
        let version = native_parent_version(parent, kind)?;
        let mut nodes = Vec::with_capacity(4);
        for format in kind.formats() {
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            nodes.push(format.folder(parent, version));
        }
        let link_id = derived_representation_id(NATIVE_LINK_PREFIX, &parent.id);
        let link = browser_link(&parent.id);
        let link_node = Node {
            id: link_id,
            parent_id: Some(parent.id.clone()),
            name: "Open in Google.url".into(),
            kind: NodeKind::File,
            size: link.len() as u64,
            modified_unix: parent.modified_unix,
            etag: None,
            content_version: Some("google-native-link:v1".into()),
            target: None,
            package: false,
        };
        nodes.push(link_node);
        Ok(DirectoryPage { nodes, next: None })
    }

    async fn native_format_children(
        &self,
        parent: &Node,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<DirectoryPage, ProviderError> {
        if cursor.is_some() {
            return Err(ProviderError::Protocol(
                "Google native format folder has no continuation",
            ));
        }
        let (format, source_id, version) = native_format_from_parent(parent).ok_or(
            ProviderError::Protocol("invalid Google native format folder"),
        )?;
        let export = tokio::select! { biased;
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Content, cancel).await?;
                if let Some(export) = self.cached_native_materialization(
                    source_id, &parent.id, format, version, parent.modified_unix,
                ).await {
                    // Reuse bytes only for the same live source. Already-open handles
                    // continue to read their digest-bound snapshot independently.
                    self.check_native_source(source_id, format, version).await?;
                    return Ok(export);
                }
                self.materialize_native_export(source_id, &parent.id, format, version, parent.modified_unix).await
            } => result?,
        };
        Ok(DirectoryPage {
            nodes: vec![export.node],
            next: None,
        })
    }

    fn native_representation<'a>(
        &self,
        node: &'a Node,
    ) -> Result<Option<(NativeFormat, &'a str, &'a str, &'a str)>, ProviderError> {
        let Some(parent_id) = node.parent_id.as_deref() else {
            return Ok(None);
        };
        let Some(format) = NativeFormat::ALL
            .into_iter()
            .find(|format| node.id.starts_with(format.export_id_prefix()))
        else {
            return Ok(None);
        };
        // Older package snapshots put exports directly below the source item.
        // New snapshots put them in a format folder derived from that identity.
        let source_id = parent_id
            .strip_prefix(format.folder_id_prefix())
            .unwrap_or(parent_id);
        valid_id(source_id)?;
        if node.id != derived_representation_id(format.export_id_prefix(), source_id) {
            return Err(ProviderError::Permission);
        }
        let content_version = node
            .content_version
            .as_deref()
            .ok_or(ProviderError::Protocol("missing Google export version"))?;
        let remainder = content_version
            .strip_prefix(format.export_version_prefix())
            .ok_or(ProviderError::Protocol("invalid Google export version"))?;
        let (version, digest) = remainder
            .split_once(':')
            .ok_or(ProviderError::Protocol("invalid Google export version"))?;
        if version.is_empty()
            || !version.bytes().all(|byte| byte.is_ascii_digit())
            || digest.len() != 64
            || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(ProviderError::Protocol("invalid Google export version"));
        }
        Ok(Some((format, source_id, version, content_version)))
    }
}

struct GoogleReadSession {
    drive: GoogleDrive,
    identity: ReadIdentity,
    node: Node,
}

#[async_trait]
impl ReadSession for GoogleReadSession {
    fn identity(&self) -> &ReadIdentity {
        &self.identity
    }

    fn window_limit(&self) -> u32 {
        8 * 1024 * 1024
    }

    async fn read_window(
        &self,
        offset: u64,
        length: u32,
        sink: &mut dyn ReadWindowSink,
        cancel: &CancellationToken,
    ) -> Result<(), ProviderError> {
        if length > self.window_limit() {
            return Err(ProviderError::Protocol("invalid Google read window"));
        }
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.drive.budget.acquire(Priority::Content, cancel).await?;
                let before = self.drive.file(&self.node.id).await?;
                let current = before.node(&self.identity.scope.collection)?;
                if current.kind != NodeKind::File
                    || current.content_revision() != self.node.content_revision()
                    || current.size != self.node.size
                {
                    return Err(ProviderError::VersionChanged);
                }
                if offset >= self.node.size || length == 0 {
                    return Ok(());
                }
                let count = (self.node.size - offset).min(u64::from(length));
                if let Some(content) = before.local_content() {
                    for chunk in content[offset as usize..(offset + count) as usize].chunks(64 * 1024) {
                        sink.write_chunk(chunk).await?;
                    }
                    return Ok(());
                }
                if !before.capabilities.as_ref().is_some_and(|c| c.can_download == Some(true)) {
                    return Err(ProviderError::Permission);
                }
                let end = offset + count - 1;
                let mut url = self.drive.url(&["files", &self.node.id])?;
                url.query_pairs_mut().append_pair("alt", "media");
                let mut response = self.drive.response(url, Some((offset, end))).await?;
                if response.headers().get("content-encoding").is_some_and(|v| v != "identity") {
                    return Err(ProviderError::Protocol("encoded Google range"));
                }
                if response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
                    let expected = format!("bytes {offset}-{end}/{}", self.node.size);
                    if response.headers().get("content-range").and_then(|v| v.to_str().ok()) != Some(expected.as_str()) {
                        return Err(ProviderError::Protocol("incorrect Google content range"));
                    }
                } else if offset != 0 || count != self.node.size {
                    return Err(ProviderError::Protocol("Google ignored content range"));
                }
                if response.content_length().is_some_and(|length| length != count) {
                    return Err(ProviderError::Protocol("short Google content range"));
                }
                let mut received = 0_u64;
                while let Some(bytes) = response.chunk().await.map_err(|_| ProviderError::Unavailable)? {
                    if bytes.len() as u64 > count.saturating_sub(received) {
                        return Err(ProviderError::Protocol("long Google content range"));
                    }
                    for chunk in bytes.chunks(64 * 1024) {
                        sink.write_chunk(chunk).await?;
                    }
                    received += bytes.len() as u64;
                }
                if received != count {
                    return Err(ProviderError::Protocol("short Google content range"));
                }
                let after = self
                    .drive
                    .file(&self.node.id)
                    .await?
                    .node(&self.identity.scope.collection)?;
                if after.kind != NodeKind::File
                    || after.content_revision() != self.node.content_revision()
                    || after.size != self.node.size
                {
                    return Err(ProviderError::VersionChanged);
                }
                Ok(())
            } => result,
        }
    }

    async fn read_range(
        &self,
        offset: u64,
        length: u32,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, ProviderError> {
        self.drive
            .read_range(&self.identity.scope, &self.node, offset, length, cancel)
            .await
    }
}

#[async_trait]
impl ReadProvider for GoogleDrive {
    fn supports_same_parent_folder_rename(&self) -> bool {
        true
    }

    fn supports_cross_parent_folder_move(&self) -> bool {
        true
    }

    fn directory_fetch_timeout(&self, parent: Option<&Node>) -> Duration {
        if parent.is_some_and(|node| native_format_from_parent(node).is_some()) {
            NATIVE_EXPORT_TIMEOUT
        } else {
            Duration::from_secs(60)
        }
    }

    fn content_read_timeout(&self, node: &Node) -> Duration {
        if node.kind == NodeKind::File
            && !node.package
            && node.target.is_none()
            && matches!(self.native_representation(node), Ok(Some(_)))
        {
            NATIVE_EXPORT_TIMEOUT
        } else {
            Duration::from_secs(30)
        }
    }

    fn retry_package_source_on_version_change(&self, parent: &Node) -> bool {
        // Each format folder embeds the exact source ID and the version that
        // generated it. Bind both levels so a refreshed package invalidates
        // its selected format's previously published artifact.
        parent.id != self.collection
            && (native_kind_from_parent(parent)
                .is_some_and(|kind| native_parent_version(parent, kind).is_ok())
                || native_format_from_parent(parent)
                    .is_some_and(|(_, source, _)| source != self.collection))
    }

    fn refresh_cached_packages_on_first_open(&self) -> bool {
        true
    }

    async fn open_read_session(
        &self,
        scope: &Scope,
        node: &Node,
        _cancel: &CancellationToken,
    ) -> Result<Option<Arc<dyn ReadSession>>, ProviderError> {
        self.check_scope(scope)?;
        if NativeFormat::ALL
            .into_iter()
            .any(|format| node.id.starts_with(format.export_id_prefix()))
            || node.id.starts_with(NATIVE_LINK_PREFIX)
        {
            return Ok(None);
        }
        valid_id(&node.id)?;
        Ok(Some(Arc::new(GoogleReadSession {
            drive: self.clone(),
            identity: ReadIdentity::new(scope, node)?,
            node: node.clone(),
        })))
    }

    async fn node(
        &self,
        scope: &Scope,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Node, ProviderError> {
        self.check_scope(scope)?;
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                // A source-change retry refreshes the selected directory by ID.
                // Format directories are projections, not Drive file resources.
                if let Some((format, source_id)) = NativeFormat::from_folder_id(id) {
                    let source = self.file(source_id).await?.node(&scope.collection)?;
                    if source.id != source_id || source_id == self.collection
                        || native_kind_from_parent(&source) != Some(format.kind())
                    {
                        return Err(ProviderError::VersionChanged);
                    }
                    return Ok(format.folder(&source, native_parent_version(&source, format.kind())?));
                }
                self.file(id).await?.node(&scope.collection)
            } => result,
        }
    }
    async fn children(
        &self,
        scope: &Scope,
        parent: &str,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<DirectoryPage, ProviderError> {
        self.check_scope(scope)?;
        valid_id(parent)?;
        let cursor: Option<DirectoryCursor> = cursor
            .map(|c| {
                if c.0.len() > 2 * MAX_TOKEN_BYTES {
                    return Err(ProviderError::Protocol("invalid directory cursor"));
                }
                serde_json::from_str(&c.0)
                    .map_err(|_| ProviderError::Protocol("invalid directory cursor"))
            })
            .transpose()?;
        if cursor
            .as_ref()
            .is_some_and(|c| c.scope != *scope || c.parent != parent)
        {
            return Err(ProviderError::Permission);
        }
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Interactive, cancel).await?;
                let page = self.list_files(Some(parent), cursor.as_ref().map(|c| c.token.as_str())).await?;
                let mut nodes = Vec::new();
                for file in page.files {
                    if !self.accepts_file(&file) || file.trashed || file.unavailable_shortcut() { continue; }
                    if file.parents.first().map(String::as_str) != Some(parent) { return Err(ProviderError::Protocol("Google returned a different parent")); }
                    nodes.push(file.node(&scope.collection)?);
                }
                let next = page.next_page_token.map(|token| serde_json::to_string(&DirectoryCursor { scope: scope.clone(), parent: parent.into(), token })
                    .map(Cursor).map_err(|_| ProviderError::Protocol("directory cursor encoding"))).transpose()?;
                Ok(DirectoryPage { nodes, next })
            } => result,
        }
    }
    async fn children_for_node(
        &self,
        scope: &Scope,
        parent: &Node,
        cursor: Option<&Cursor>,
        cancel: &CancellationToken,
    ) -> Result<DirectoryPage, ProviderError> {
        self.check_scope(scope)?;
        if parent.package && native_kind_from_parent(parent).is_some() {
            if parent.id == scope.collection {
                return Err(ProviderError::Protocol(
                    "Google root cannot be a native package",
                ));
            }
            return self.native_package_children(parent, cursor, cancel).await;
        }
        if parent.package && native_format_from_parent(parent).is_some() {
            return self.native_format_children(parent, cursor, cancel).await;
        }
        self.children(scope, &parent.id, cursor, cancel).await
    }
    async fn staged_content(
        &self,
        scope: &Scope,
        node: &Node,
        cancel: &CancellationToken,
    ) -> Result<Option<Arc<[u8]>>, ProviderError> {
        self.check_scope(scope)?;
        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        let Some((_kind, _source_id, _version, content_version)) =
            self.native_representation(node)?
        else {
            return Ok(None);
        };
        let identity = format!("{}:{content_version}", node.id);
        let bytes = self
            .cached_native_export(&identity)
            .await
            .ok_or(ProviderError::VersionChanged)?;
        if bytes.len() as u64 != node.size {
            return Err(ProviderError::VersionChanged);
        }
        Ok(Some(bytes))
    }
    async fn read_range(
        &self,
        scope: &Scope,
        node: &Node,
        offset: u64,
        length: u32,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, ProviderError> {
        self.check_scope(scope)?;
        if node.kind != NodeKind::File || length > 8 * 1024 * 1024 {
            return Err(ProviderError::Protocol("invalid Google read range"));
        }
        if node.id.starts_with(NATIVE_LINK_PREFIX) {
            let source_id = node
                .parent_id
                .as_deref()
                .ok_or(ProviderError::Protocol("missing Google native link source"))?;
            valid_id(source_id)?;
            if node.id != derived_representation_id(NATIVE_LINK_PREFIX, source_id)
                || node.content_version.as_deref() != Some("google-native-link:v1")
            {
                return Err(ProviderError::Permission);
            }
            let bytes = browser_link(source_id);
            if node.size != bytes.len() as u64 {
                return Err(ProviderError::VersionChanged);
            }
            if offset >= node.size || length == 0 {
                return Ok(Vec::new());
            }
            let count = (node.size - offset).min(u64::from(length));
            return Ok(bytes[offset as usize..(offset + count) as usize].to_vec());
        }
        if let Some((format, source_id, version, content_version)) =
            self.native_representation(node)?
        {
            let parent_id = node
                .parent_id
                .as_deref()
                .ok_or(ProviderError::Protocol("missing Google export parent"))?;
            let identity = format!("{}:{content_version}", node.id);
            let bytes = if let Some(bytes) = self.cached_native_export(&identity).await {
                bytes
            } else {
                let export = tokio::select! { biased;
                    _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                    result = async {
                        let _permit = self.budget.acquire(Priority::Content, cancel).await?;
                        self.materialize_native_export(source_id, parent_id, format, version, node.modified_unix).await
                    } => result?,
                };
                if export.node.id != node.id
                    || export.node.size != node.size
                    || export.node.content_version != node.content_version
                {
                    return Err(ProviderError::VersionChanged);
                }
                export.bytes
            };
            if bytes.len() as u64 != node.size {
                return Err(ProviderError::VersionChanged);
            }
            if offset >= node.size || length == 0 {
                return Ok(Vec::new());
            }
            let count = (node.size - offset).min(u64::from(length));
            return Ok(bytes[offset as usize..(offset + count) as usize].to_vec());
        }
        valid_id(&node.id)?;
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(ProviderError::Cancelled),
            result = async {
                let _permit = self.budget.acquire(Priority::Content, cancel).await?;
                let before = self.file(&node.id).await?;
                let current = before.node(&scope.collection)?;
                if current.kind != NodeKind::File || current.content_revision() != node.content_revision() || current.size != node.size {
                    return Err(ProviderError::VersionChanged);
                }
                if offset >= node.size || length == 0 { return Ok(Vec::new()); }
                let count = (node.size - offset).min(u64::from(length));
                if let Some(content) = before.local_content() { return Ok(content[offset as usize..(offset + count) as usize].to_vec()); }
                if !before.capabilities.as_ref().is_some_and(|c| c.can_download == Some(true)) { return Err(ProviderError::Permission); }
                let end = offset + count - 1;
                let mut url = self.url(&["files", &node.id])?;
                url.query_pairs_mut().append_pair("alt", "media");
                let response = self.response(url, Some((offset,end))).await?;
                if response.headers().get("content-encoding").is_some_and(|v| v != "identity") {
                    return Err(ProviderError::Protocol("encoded Google range"));
                }
                if response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
                    let expected = format!("bytes {offset}-{end}/{}", node.size);
                    if response.headers().get("content-range").and_then(|v| v.to_str().ok()) != Some(expected.as_str()) {
                        return Err(ProviderError::Protocol("incorrect Google content range"));
                    }
                } else if offset != 0 || count != node.size { return Err(ProviderError::Protocol("Google ignored content range")); }
                let bytes = super::transport::body(response, count as usize).await?;
                if bytes.len() != count as usize { return Err(ProviderError::Protocol("short Google content range")); }
                let after = self.file(&node.id).await?.node(&scope.collection)?;
                if after.kind != NodeKind::File || after.content_revision() != node.content_revision() || after.size != node.size {
                    return Err(ProviderError::VersionChanged);
                }
                Ok(bytes)
            } => result,
        }
    }

    async fn item_web_url(
        &self,
        scope: &Scope,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, ProviderError> {
        self.check_scope(scope)?;
        let source = lookup_source_id(id)?;
        if source == self.collection {
            // The service already holds the selected drive's root URL.
            return Ok(None);
        }
        let node = self.node(scope, source, cancel).await?;
        if node.id != source || !matches_format_source(id, native_kind_from_parent(&node)) {
            return Err(ProviderError::VersionChanged);
        }
        Ok(Some(
            if native_kind_from_parent(&node) == Some(NativeKind::Drawing) {
                drawing_url(source)
            } else if node.kind == NodeKind::Folder && !node.package {
                format!("https://drive.google.com/drive/folders/{source}")
            } else {
                format!("https://drive.google.com/open?id={source}")
            },
        ))
    }

    async fn item_sharing(
        &self,
        scope: &Scope,
        id: &str,
        tenant: &str,
        cancel: &CancellationToken,
    ) -> Result<cirrove_core::sharing::ProviderSharingInquiry, cirrove_core::sharing::ShareError>
    {
        self.inquire_item_sharing(scope, id, tenant, cancel).await
    }

    async fn prepare_share_link(
        &self,
        scope: &Scope,
        tenant: &str,
        params: &cirrove_core::sharing::ShareLinkParams,
        cancel: &CancellationToken,
    ) -> Result<Box<dyn cirrove_core::sharing::PreparedShareLink>, cirrove_core::sharing::ShareError>
    {
        self.prepare_item_share_link(scope, tenant, params, cancel)
            .await
    }
}
