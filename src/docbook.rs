//! DocBook XML to Markdown converter.
//!
//! Converts DocBook XML documents to markdown.

use async_trait::async_trait;
use bytes::Bytes;
use object_store::{ObjectStore, ObjectStoreExt};
use quick_xml::events::Event;
use quick_xml::reader::Reader;
use quick_xml::XmlVersion;
use std::sync::Arc;

use crate::error::MarkitdownError;
use crate::model::{ContentBlock, ConversionOptions, Document, DocumentConverter, Page};

/// DocBook XML to Markdown converter
pub struct DocBookConverter;

impl DocBookConverter {
    fn convert_docbook(bytes: &[u8]) -> Result<Document, MarkitdownError> {
        let content = String::from_utf8_lossy(bytes);
        let mut document = Document::new();
        let mut page = Page::new(1);

        let markdown = Self::docbook_to_markdown(&content)?;
        page.add_content(ContentBlock::Markdown(markdown));
        document.add_page(page);

        Ok(document)
    }

    fn docbook_to_markdown(content: &str) -> Result<String, MarkitdownError> {
        let mut reader = Reader::from_str(content);
        reader.config_mut().trim_text(true);

        let mut result = String::new();
        let mut buf = Vec::new();
        let mut text_stack: Vec<String> = Vec::new();
        let mut in_para = false;
        let mut in_emphasis = false;
        let mut emphasis_role = String::new();
        let mut in_code = false;
        let mut in_link = false;
        let mut link_url = String::new();
        let mut list_depth: usize = 0;
        let mut in_listitem = false;

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(ref e)) => {
                    match e.name().as_ref() {
                        // Sections and titles
                        "chapter" | "article" | "book" => {}
                        "section" | "sect1" | "sect2" | "sect3" | "sect4" => {}
                        "title" => {
                            text_stack.push(String::new());
                        }
                        "para" | "simpara" => {
                            in_para = true;
                            text_stack.push(String::new());
                        }

                        // Inline formatting
                        "emphasis" => {
                            in_emphasis = true;
                            // Check for role attribute
                            for attr in e.attributes().flatten() {
                                if attr.key.as_ref() == "role" {
                                    emphasis_role = attr
                                        .normalized_value(XmlVersion::Implicit1_0)
                                        .map(|s| s.to_string())
                                        .unwrap_or_default();
                                }
                            }
                        }
                        "literal" | "code" | "computeroutput" => {
                            in_code = true;
                        }
                        "link" | "ulink" | "xref" => {
                            in_link = true;
                            for attr in e.attributes().flatten() {
                                if attr.key.as_ref() == "url"
                                    || attr.key.as_ref() == "xlink:href"
                                    || attr.key.as_ref() == "linkend"
                                {
                                    link_url = attr
                                        .normalized_value(XmlVersion::Implicit1_0)
                                        .map(|s| s.to_string())
                                        .unwrap_or_default();
                                }
                            }
                        }

                        // Lists
                        "itemizedlist" | "orderedlist" | "variablelist" => {
                            list_depth += 1;
                        }
                        "listitem" => {
                            in_listitem = true;
                        }

                        // Code blocks
                        "programlisting" | "screen" | "literallayout" => {
                            result.push_str("```\n");
                        }

                        // Block quotes
                        "blockquote" => {
                            result.push_str("> ");
                        }

                        _ => {}
                    }
                }
                Ok(Event::End(ref e)) => {
                    match e.name().as_ref() {
                        "title" => {
                            if let Some(text) = text_stack.pop() {
                                // Determine heading level based on context
                                // For simplicity, use ## for all titles
                                result.push_str(&format!("## {}\n\n", text.trim()));
                            }
                        }
                        "para" | "simpara" => {
                            if let Some(text) = text_stack.pop() {
                                let prefix = if in_listitem && list_depth > 0 {
                                    let indent = "  ".repeat(list_depth.saturating_sub(1));
                                    format!("{}- ", indent)
                                } else {
                                    String::new()
                                };
                                result.push_str(&format!("{}{}\n\n", prefix, text.trim()));
                            }
                            in_para = false;
                        }
                        "emphasis" => {
                            in_emphasis = false;
                            emphasis_role.clear();
                        }
                        "literal" | "code" | "computeroutput" => {
                            in_code = false;
                        }
                        "link" | "ulink" | "xref" => {
                            in_link = false;
                            link_url.clear();
                        }
                        "itemizedlist" | "orderedlist" | "variablelist" => {
                            list_depth = list_depth.saturating_sub(1);
                        }
                        "listitem" => {
                            in_listitem = false;
                        }
                        "programlisting" | "screen" | "literallayout" => {
                            result.push_str("```\n\n");
                        }
                        _ => {}
                    }
                }
                Ok(Event::Text(e)) => {
                    let text = e.xml10_content().into_owned();

                    // Apply formatting
                    let formatted = if in_code {
                        format!("`{}`", text)
                    } else if in_emphasis {
                        if emphasis_role == "bold" || emphasis_role == "strong" {
                            format!("**{}**", text)
                        } else {
                            format!("*{}*", text)
                        }
                    } else if in_link && !link_url.is_empty() {
                        format!("[{}]({})", text, link_url)
                    } else {
                        text
                    };

                    // Add to current context
                    if let Some(current) = text_stack.last_mut() {
                        current.push_str(&formatted);
                    } else if in_para || !formatted.trim().is_empty() {
                        result.push_str(&formatted);
                    }
                }
                Ok(Event::Eof) => break,
                Err(e) => {
                    return Err(MarkitdownError::ParseError(format!(
                        "DocBook parse error: {}",
                        e
                    )));
                }
                _ => {}
            }
            buf.clear();
        }

        Ok(result)
    }
}

#[async_trait]
impl DocumentConverter for DocBookConverter {
    async fn convert(
        &self,
        store: Arc<dyn ObjectStore>,
        path: &object_store::path::Path,
        options: Option<ConversionOptions>,
    ) -> Result<Document, MarkitdownError> {
        let result = store.get(path).await?;
        let bytes = result.bytes().await?;
        self.convert_bytes(bytes, options).await
    }

    async fn convert_bytes(
        &self,
        bytes: Bytes,
        _options: Option<ConversionOptions>,
    ) -> Result<Document, MarkitdownError> {
        Self::convert_docbook(&bytes)
    }

    fn supported_extensions(&self) -> &[&str] {
        &[".docbook", ".docbook4", ".docbook5", ".dbk"]
    }
}
