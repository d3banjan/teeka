//! W3C Web Annotation text selectors and the `SpecificResource` that
//! carries them. Positions count Unicode code points, as the W3C model
//! requires (and as Python's `str` indexes do).

use serde::{Deserialize, Serialize};
use std::fmt;

/// The quoted text plus the text just before and after it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextQuoteSelector {
    pub exact: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub suffix: String,
}

/// Start and end of the span in code points, end exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextPositionSelector {
    pub start: usize,
    pub end: usize,
}

/// A span of one snapshot, named by both a quote and a position.
///
/// Serializes to the W3C form:
/// `{"type":"SpecificResource","source":…,"selector":[{"type":"TextQuoteSelector",…},{"type":"TextPositionSelector",…}]}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "WireAnchor", try_from = "WireAnchor")]
pub struct TextAnchor {
    /// Id of the snapshot the selectors were made against.
    pub source: String,
    pub quote: TextQuoteSelector,
    pub position: TextPositionSelector,
    /// How many separate copies of the quote the snapshot held, counted when
    /// the anchor was made. `None` for anchors made before this was stored.
    pub copies: Option<usize>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type")]
enum WireSelector {
    TextQuoteSelector(TextQuoteSelector),
    TextPositionSelector(TextPositionSelector),
}

#[derive(Serialize, Deserialize)]
struct WireAnchor {
    #[serde(rename = "type")]
    kind: String,
    source: String,
    selector: Vec<WireSelector>,
    /// Teeka's own addition to the W3C form; readers that do not know it
    /// ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copies: Option<usize>,
}

impl From<TextAnchor> for WireAnchor {
    fn from(a: TextAnchor) -> Self {
        WireAnchor {
            kind: "SpecificResource".into(),
            source: a.source,
            selector: vec![
                WireSelector::TextQuoteSelector(a.quote),
                WireSelector::TextPositionSelector(a.position),
            ],
            copies: a.copies,
        }
    }
}

/// Why a W3C `SpecificResource` could not be read as a [`TextAnchor`].
#[derive(Debug, PartialEq, Eq)]
pub struct WireError(&'static str);

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for WireError {}

impl TryFrom<WireAnchor> for TextAnchor {
    type Error = WireError;

    fn try_from(w: WireAnchor) -> Result<Self, WireError> {
        if w.kind != "SpecificResource" {
            return Err(WireError("type must be SpecificResource"));
        }
        let (mut quote, mut position) = (None, None);
        for s in w.selector {
            match s {
                WireSelector::TextQuoteSelector(q) if quote.is_none() => quote = Some(q),
                WireSelector::TextPositionSelector(p) if position.is_none() => position = Some(p),
                _ => return Err(WireError("at most one selector of each type")),
            }
        }
        let quote = quote.ok_or(WireError("missing TextQuoteSelector"))?;
        let position = position.ok_or(WireError("missing TextPositionSelector"))?;
        if position.start > position.end {
            return Err(WireError("TextPositionSelector start is after end"));
        }
        Ok(TextAnchor {
            source: w.source,
            quote,
            position,
            copies: w.copies,
        })
    }
}
