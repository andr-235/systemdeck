use serde::{Deserialize, Serialize};

/// Порядок вывода категорий типов файлов в подкатегории Sidebar.
pub const FILE_TYPE_CATEGORIES: [FileTypeCategory; 9] = [
    FileTypeCategory::Documents,
    FileTypeCategory::Images,
    FileTypeCategory::Video,
    FileTypeCategory::Audio,
    FileTypeCategory::Archives,
    FileTypeCategory::Installers,
    FileTypeCategory::Code,
    FileTypeCategory::System,
    FileTypeCategory::Other,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FileTypeCategory {
    #[serde(rename = "Documents")]
    Documents,
    #[serde(rename = "Images")]
    Images,
    #[serde(rename = "Video")]
    Video,
    #[serde(rename = "Audio")]
    Audio,
    #[serde(rename = "Archives")]
    Archives,
    #[serde(rename = "Installers")]
    Installers,
    #[serde(rename = "Code")]
    Code,
    #[serde(rename = "System")]
    System,
    #[serde(rename = "Other")]
    Other,
}

impl FileTypeCategory {
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Documents => 0,
            Self::Images => 1,
            Self::Video => 2,
            Self::Audio => 3,
            Self::Archives => 4,
            Self::Installers => 5,
            Self::Code => 6,
            Self::System => 7,
            Self::Other => 8,
        }
    }
}

pub fn classify_file_type_category(file_name: &str) -> FileTypeCategory {
    let name = file_name.trim();
    if name.is_empty() || name == "." {
        return FileTypeCategory::Other;
    }
    let Some(dot_index) = name.rfind('.') else {
        return FileTypeCategory::Other;
    };
    if dot_index == 0 {
        return FileTypeCategory::Other;
    }
    let extension = name[dot_index + 1..].to_ascii_lowercase();
    category_by_extension(&extension).unwrap_or(FileTypeCategory::Other)
}

fn category_by_extension(extension: &str) -> Option<FileTypeCategory> {
    use FileTypeCategory::{Archives, Audio, Code, Documents, Images, Installers, System, Video};
    Some(match extension {
        // Images
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "tiff" | "tif" | "ico"
        | "heic" | "avif" => Images,
        // Documents
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp"
        | "rtf" | "txt" | "md" | "csv" | "tsv" | "epub" | "log" => Documents,
        // Video
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "flv" | "webm" | "m4v" | "mpg" | "mpeg"
        | "m2ts" => Video,
        // Audio
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "oga" | "opus" | "m4a" | "wma" | "mid"
        | "midi" => Audio,
        // Archives
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" | "cab" | "arj"
        | "lz" | "lzma" => Archives,
        // Installers
        "exe" | "msi" | "msp" | "msix" | "appx" => Installers,
        // Code
        "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "hpp" | "cc" | "cxx"
        | "cs" | "java" | "py" | "rb" | "go" | "rs" | "swift" | "kt" | "php" | "sh" | "pl"
        | "lua" | "sql" | "html" | "htm" | "css" | "scss" | "less" | "xaml" | "json" | "xml"
        | "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "graphql" | "vue" | "svelte" => Code,
        // System
        "dll" | "sys" | "drv" | "vxd" | "ocx" | "mui" | "nls" | "pdb" | "manifest" => System,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_serialize_to_shared_strings_in_declared_order() {
        let serialized: Vec<String> = FILE_TYPE_CATEGORIES
            .iter()
            .map(|category| serde_json::to_string(category).unwrap())
            .collect();
        assert_eq!(
            serialized,
            vec![
                "\"Documents\"",
                "\"Images\"",
                "\"Video\"",
                "\"Audio\"",
                "\"Archives\"",
                "\"Installers\"",
                "\"Code\"",
                "\"System\"",
                "\"Other\"",
            ]
        );
    }

    #[test]
    fn classifies_by_lowercased_extension_case_insensitively() {
        let cases = [
            ("photo.PNG", FileTypeCategory::Images),
            ("pic.jpg", FileTypeCategory::Images),
            ("report.DOCX", FileTypeCategory::Documents),
            ("movie.mkv", FileTypeCategory::Video),
            ("song.flac", FileTypeCategory::Audio),
            ("archive.tar.gz", FileTypeCategory::Archives),
            ("setup.EXE", FileTypeCategory::Installers),
            ("main.rs", FileTypeCategory::Code),
            ("kernel32.dll", FileTypeCategory::System),
            ("unknown.xyz", FileTypeCategory::Other),
        ];
        for (file_name, expected) in cases {
            assert_eq!(
                classify_file_type_category(file_name),
                expected,
                "{file_name}"
            );
        }
    }

    #[test]
    fn handles_empty_leading_dot_and_trimmed_names_like_electron() {
        assert_eq!(classify_file_type_category(""), FileTypeCategory::Other);
        assert_eq!(classify_file_type_category("."), FileTypeCategory::Other);
        assert_eq!(classify_file_type_category(" . "), FileTypeCategory::Other);
        assert_eq!(
            classify_file_type_category(" .txt"),
            FileTypeCategory::Other
        );
        assert_eq!(
            classify_file_type_category("README"),
            FileTypeCategory::Other
        );
        assert_eq!(
            classify_file_type_category(" readme.MD "),
            FileTypeCategory::Documents
        );
        assert_eq!(
            classify_file_type_category("file."),
            FileTypeCategory::Other
        );
    }
}
