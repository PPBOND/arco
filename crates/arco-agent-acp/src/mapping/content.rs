use super::*;

pub fn prompt(content: &[ContentBlock], cwd: &Path, image: bool) -> Result<Vec<Value>> {
    content
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => Ok(json!({ "type": "text", "text": text })),
            ContentBlock::Image {
                mime_type,
                data,
                uri,
            } => {
                if !image {
                    return Err(bad_content("ACP agent does not accept images"));
                }
                let data = data
                    .as_deref()
                    .or_else(|| {
                        uri.as_deref()?
                            .strip_prefix("data:")?
                            .split_once(";base64,")
                            .filter(|(mime, _)| *mime == mime_type)
                            .map(|(_, data)| data)
                    })
                    .ok_or_else(|| bad_content("ACP images require a base64 payload"))?;
                let mut block = json!({ "type": "image", "mimeType": mime_type, "data": data });
                if let Some(uri) = uri {
                    block["uri"] = json!(uri);
                }
                Ok(block)
            }
            ContentBlock::File { path, name } => {
                let file = Path::new(path);
                let file = if file.is_absolute() {
                    file.to_path_buf()
                } else {
                    cwd.join(file)
                };
                let name = name
                    .as_deref()
                    .or_else(|| file.file_name().and_then(|name| name.to_str()))
                    .unwrap_or(path);
                Ok(json!({ "type": "resource_link", "uri": file_uri(&file), "name": name }))
            }
        })
        .collect()
}

pub(super) fn file_uri(file: &Path) -> String {
    let path = file.to_string_lossy();
    #[cfg(windows)]
    let path = {
        let path = path.replace('\\', "/");
        if let Some(unc) = path.strip_prefix("//?/UNC/") {
            format!("//{unc}")
        } else {
            path.strip_prefix("//?/").unwrap_or(&path).to_owned()
        }
    };
    let mut uri = String::from("file://");
    #[cfg(windows)]
    let path = if let Some(unc) = path.strip_prefix("//") {
        unc
    } else {
        uri.push('/');
        &path
    };
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").unwrap();
        }
    }
    uri
}

pub fn content(value: &Value) -> Option<ContentBlock> {
    match value["type"].as_str()? {
        "text" => Some(ContentBlock::Text {
            text: string(value, "text")?,
        }),
        "image" => Some(ContentBlock::Image {
            mime_type: string(value, "mimeType")?,
            data: string(value, "data"),
            uri: string(value, "uri"),
        }),
        "resource_link" | "resource" => {
            let resource = value.get("resource").unwrap_or(value);
            Some(ContentBlock::File {
                path: file_path(&string(resource, "uri")?),
                name: string(value, "name"),
            })
        }
        _ => None,
    }
}
