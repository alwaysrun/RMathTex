//! Third-party text conversions plus the whitelist capability scan.

use std::fmt::Write as _;

use crate::document::{Document, Inline};
use crate::model::{AppError, Coverage, CoverageLevel, MSG_UNSUPPORTED};

/// Commands accepted by all three parsers (appendix A.2 Core set).
const CORE_COMMANDS: &[&str] = &[
    "frac",
    "sqrt",
    "binom",
    "left",
    "right",
    "text",
    "mathrm",
    "mathbf",
    "mathit",
    "mathsf",
    "mathtt",
    "mathbb",
    "mathcal",
    "mathscr",
    "mathfrak",
    "operatorname",
    "boldsymbol",
    "infty",
    "partial",
    "nabla",
    "hbar",
    "aleph",
    "le",
    "leq",
    "ge",
    "geq",
    "ne",
    "neq",
    "approx",
    "equiv",
    "sim",
    "propto",
    "ll",
    "gg",
    "times",
    "cdot",
    "pm",
    "mp",
    "div",
    "circ",
    "ast",
    "star",
    "to",
    "rightarrow",
    "Rightarrow",
    "Leftarrow",
    "leftarrow",
    "iff",
    "leftrightarrow",
    "mapsto",
    "longrightarrow",
    "Longrightarrow",
    "implies",
    "impliedby",
    "in",
    "notin",
    "ni",
    "subset",
    "subseteq",
    "supset",
    "supseteq",
    "cup",
    "cap",
    "setminus",
    "emptyset",
    "varnothing",
    "forall",
    "exists",
    "nexists",
    "neg",
    "lnot",
    "land",
    "lor",
    "mid",
    "parallel",
    "perp",
    "sum",
    "prod",
    "coprod",
    "bigcup",
    "bigcap",
    "int",
    "iint",
    "iiint",
    "oint",
    "lim",
    "max",
    "min",
    "sup",
    "inf",
    "sin",
    "cos",
    "tan",
    "cot",
    "sec",
    "csc",
    "arcsin",
    "arccos",
    "arctan",
    "sinh",
    "cosh",
    "tanh",
    "log",
    "ln",
    "exp",
    "det",
    "dim",
    "ker",
    "deg",
    "gcd",
    "Pr",
    "arg",
    "hom",
    "hat",
    "bar",
    "vec",
    "tilde",
    "dot",
    "ddot",
    "check",
    "breve",
    "acute",
    "grave",
    "overline",
    "underline",
    "widehat",
    "widetilde",
    "overbrace",
    "underbrace",
    "overset",
    "underset",
    "stackrel",
    "boxed",
    "not",
    "langle",
    "rangle",
    "lvert",
    "rvert",
    "lVert",
    "rVert",
    "vert",
    "Vert",
    "quad",
    "qquad",
    "enspace",
    "thinspace",
    "ell",
    "ldots",
    "cdots",
    "dots",
    "vdots",
    "ddots",
    "dotsb",
    "alpha",
    "beta",
    "gamma",
    "delta",
    "epsilon",
    "varepsilon",
    "zeta",
    "eta",
    "theta",
    "vartheta",
    "iota",
    "kappa",
    "lambda",
    "mu",
    "nu",
    "xi",
    "omicron",
    "pi",
    "varpi",
    "rho",
    "varrho",
    "sigma",
    "varsigma",
    "tau",
    "upsilon",
    "phi",
    "varphi",
    "chi",
    "psi",
    "omega",
    "Gamma",
    "Delta",
    "Theta",
    "Lambda",
    "Xi",
    "Pi",
    "Sigma",
    "Upsilon",
    "Phi",
    "Psi",
    "Omega",
    "begin",
    "end",
];

/// Constructs that render but are outside the three-parser intersection.
///
/// The size modifiers and `\oiint` are listed here because their OMML
/// conversion is not available in the pinned `easydoc-math` release; appendix
/// A.6 rule 2 demotes a Core candidate as soon as one chain fails.
const EXTENDED_MARKERS: &[&str] = &[
    "textcolor",
    "color",
    "colorbox",
    "substack",
    "xrightarrow",
    "cancel",
    "tag",
    "middle",
    "phantom",
    "limits",
    "nolimits",
    "operatorname*",
    "hspace",
    "vspace",
    "big",
    "Big",
    "bigg",
    "Bigg",
    "oiint",
];

/// Constructs that are rejected outright (appendix A.5).
const UNSUPPORTED_MARKERS: &[&str] = &[
    "tikz",
    "tikzpicture",
    "pgf",
    "ce",
    "mhchem",
    "chemfig",
    "section",
    "subsection",
    "subsubsection",
    "paragraph",
    "documentclass",
    "usepackage",
    "newcommand",
    "renewcommand",
    "providecommand",
    "def",
    "newenvironment",
    "input",
    "include",
    "includegraphics",
    "title",
    "author",
    "maketitle",
    "label",
    "ref",
    "cite",
    "bibliography",
    "bibliographystyle",
    "document",
];

/// Environment names accepted by all three parsers.
const CORE_ENVIRONMENTS: &[&str] = &[
    "matrix", "pmatrix", "bmatrix", "Bmatrix", "vmatrix", "Vmatrix",
];

/// Multi-line environments: preview and exports work, Office paths are best effort.
const EXTENDED_ENVIRONMENTS: &[&str] = &[
    "aligned",
    "align",
    "align*",
    "gather",
    "gather*",
    "split",
    "array",
    "cases",
    "equation",
    "equation*",
    "eqnarray",
    "multline",
    "multline*",
    "gathered",
];

/// Environment names rejected outright.
const UNSUPPORTED_ENVIRONMENTS: &[&str] =
    &["tikzpicture", "document", "tabular", "figure", "table"];

/// Label reported for a command that appears in no table.
const UNLISTED_COMMAND: &str = "未收录命令";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Core,
    Extended,
    Unsupported,
    Unlisted,
}

/// Converts a Markdown document into a mixed HTML fragment for Word.
///
/// Prose is escaped and stays text; every formula becomes an inline MathML
/// island, which Word imports as a native editable equation. Unsupported
/// constructs abort the whole copy through [`to_mathml`].
pub fn document_to_html(document: &Document) -> Result<String, AppError> {
    let mut html = String::from("<p>");
    for (index, paragraph) in document.blocks.iter().enumerate() {
        if index > 0 {
            html.push_str("</p><p>");
        }
        for inline in paragraph {
            match inline {
                Inline::Text(text) => escape_html(text, &mut html),
                Inline::Math { latex, display } => {
                    html.push_str(&to_mathml(latex, *display)?);
                }
            }
        }
    }
    html.push_str("</p>");
    Ok(html)
}

fn escape_html(text: &str, output: &mut String) {
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            _ => output.push(character),
        }
    }
}

/// Converts a normalized body to Presentation MathML.
pub fn to_mathml(latex: &str, display: bool) -> Result<String, AppError> {
    reject_unsupported(latex)?;
    let style = if display {
        latex2mathml::DisplayStyle::Block
    } else {
        latex2mathml::DisplayStyle::Inline
    };
    latex2mathml::latex_to_mathml(latex, style)
        .map_err(|error| AppError::caused("E301", "MathML 转换失败", error))
}

/// Converts a normalized body to a complete `<m:oMath>` element.
pub fn to_omml(latex: &str) -> Result<String, AppError> {
    reject_unsupported(latex)?;
    easydoc_math::latex_to_omml::convert(latex)
        .map_err(|error| AppError::caused("E303", "OMML 转换失败", error))
}

/// Converts source rows into one MathML table so Office keeps hard line breaks.
///
/// Word maps `<mtable>` to a multi-row equation, whereas a flat `<math>` would
/// fold the newlines into spaces. Blank rows stay as empty cells so the copied
/// gap survives the import.
pub fn rows_to_mathml(rows: &[&str], display: bool) -> Result<String, AppError> {
    let mut table = String::from("<mtable>");
    for row in rows {
        table.push_str("<mtr><mtd>");
        if !row.is_empty() {
            let mathml = to_mathml(row, display)?;
            table.push_str(mathml_inner(&mathml));
        }
        table.push_str("</mtd></mtr>");
    }
    table.push_str("</mtable>");
    let display = if display { "block" } else { "inline" };
    Ok(format!(
        r#"<math xmlns="http://www.w3.org/1998/Math/MathML" display="{display}">{table}</math>"#
    ))
}

/// Converts source rows into one `<m:eqArr>`, Word's native multi-line form.
pub fn rows_to_omml(rows: &[&str]) -> Result<String, AppError> {
    let mut array = String::from("<m:eqArr>");
    for row in rows {
        array.push_str("<m:e>");
        if !row.is_empty() {
            array.push_str(omml_inner(&to_omml(row)?));
        }
        array.push_str("</m:e>");
    }
    array.push_str("</m:eqArr>");
    Ok(format!("<m:oMath>{array}</m:oMath>"))
}

/// Converts an `<m:oMath>` element back to LaTeX.
pub fn from_omml(omml: &str) -> Result<String, AppError> {
    easydoc_math::omml_to_latex::convert(omml)
        .map_err(|error| AppError::caused("E304", "OMML 还原 LaTeX 失败", error))
}

/// Keeps the inner content of `<m:oMath>` for callers that own the root.
pub(crate) fn omml_inner(omml: &str) -> &str {
    let trimmed = omml.trim();
    if !trimmed.starts_with("<m:oMath") {
        return trimmed;
    }
    let Some(open_end) = trimmed.find('>') else {
        return trimmed;
    };
    let body = &trimmed[open_end + 1..];
    body.strip_suffix("</m:oMath>").unwrap_or(body)
}

/// Keeps the inner content of `<math>` so callers can rebuild the root.
fn mathml_inner(mathml: &str) -> &str {
    let trimmed = mathml.trim();
    let Some(open_end) = trimmed.find('>') else {
        return trimmed;
    };
    let body = &trimmed[open_end + 1..];
    body.strip_suffix("</math>").unwrap_or(body)
}

// ------------------------------------------------------------ OMML to RTF

/// OMML elements that carry a property group named `<name>Pr` and arguments.
const RTF_OBJECTS: &[&str] = &[
    "f",
    "sSup",
    "sSub",
    "sSubSup",
    "rad",
    "nary",
    "d",
    "acc",
    "bar",
    "groupChr",
    "limLow",
    "limUpp",
    "borderBox",
    "box",
    "phant",
    "m",
    "eqArr",
    "func",
    "sPre",
];

/// OMML argument containers whose RTF form is the same group with a `\m` prefix.
const RTF_ARGUMENTS: &[&str] = &["e", "num", "den", "sup", "sub", "deg", "lim", "fName"];

/// OMML property elements encoded as `{\m<name> <value>}`.
const RTF_PROPERTIES: &[&str] = &[
    "begChr", "endChr", "sepChr", "chr", "type", "pos", "vertJc", "limLoc", "grow", "baseJc",
    "plcHide", "subHide", "supHide", "degHide", "show", "zeroAsc", "zeroDesc", "zeroWid",
    "maxDist", "objDist", "rSp", "rSpRule", "cGp", "cGpRule", "count", "mcJc", "aln", "brk", "jc",
];

/// Boolean properties: OMML stores `1`/`0`, RTF expects `on`/`off`.
const RTF_BOOLEAN_PROPERTIES: &[&str] = &[
    "grow", "plcHide", "subHide", "supHide", "degHide", "show", "zeroAsc", "zeroDesc", "zeroWid",
];

/// Converts an `<m:oMath>` element to a complete RTF document with native math.
///
/// Word 2007 and later import the `\mmath` control words as an editable
/// equation, so this is the compatibility path for hosts whose MathML
/// clipboard importer is missing or lossy (for example Office 2019). The
/// converter walks the OMML tree itself to avoid a new XML dependency; any
/// element outside the generated subset fails with `E306` instead of being
/// silently dropped.
pub fn omml_to_rtf(omml: &str, display: bool) -> Result<String, AppError> {
    let nodes = XmlCursor::new(omml).parse_document()?;
    let math = find_element(&nodes, "oMath").ok_or_else(|| rtf_error("未找到 m:oMath"))?;
    let content = render_children(&math.children)?;
    let mut rtf =
        String::from("{\\rtf1\\ansi\\ansicpg1252\\deff0{\\fonttbl{\\f0\\fnil Cambria Math;}}");
    if display {
        rtf.push_str("{\\mmath{\\*\\moMathPara{\\*\\moMath{");
        rtf.push_str(&content);
        rtf.push_str("}}}");
        rtf.push_str("{\\mmathPict{}}");
        rtf.push('}');
        rtf.push_str("\\par");
    } else {
        rtf.push_str("{\\mmath{\\*\\moMath{");
        rtf.push_str(&content);
        rtf.push_str("}}");
        rtf.push_str("{\\mmathPict{}}");
        rtf.push('}');
    }
    rtf.push('}');
    Ok(rtf)
}

fn rtf_error(detail: impl Into<String>) -> AppError {
    AppError::new("E306", format!("OMML 转 RTF 失败：{}", detail.into()))
}

#[derive(Debug)]
struct XmlElement {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<XmlNode>,
}

#[derive(Debug)]
enum XmlNode {
    Element(XmlElement),
    Text(String),
}

struct XmlCursor<'a> {
    input: &'a str,
    position: usize,
}

impl<'a> XmlCursor<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, position: 0 }
    }

    fn parse_document(mut self) -> Result<Vec<XmlNode>, AppError> {
        let nodes = self.parse_nodes()?;
        self.skip_whitespace();
        if self.position < self.input.len() {
            return Err(rtf_error("根元素之后存在多余内容"));
        }
        if nodes.is_empty() {
            return Err(rtf_error("输入为空"));
        }
        Ok(nodes)
    }

    fn rest(&self) -> &'a str {
        &self.input[self.position..]
    }

    fn skip_whitespace(&mut self) {
        let bytes = self.input.as_bytes();
        while self.position < bytes.len() && bytes[self.position].is_ascii_whitespace() {
            self.position += 1;
        }
    }

    fn skip_sequence(&mut self, needle: &str) -> Result<(), AppError> {
        let found = self
            .rest()
            .find(needle)
            .ok_or_else(|| rtf_error("注释或声明未闭合"))?;
        self.position += found + needle.len();
        Ok(())
    }

    fn parse_nodes(&mut self) -> Result<Vec<XmlNode>, AppError> {
        let mut nodes = Vec::new();
        loop {
            if self.position >= self.input.len() || self.rest().starts_with("</") {
                return Ok(nodes);
            }
            if self.rest().starts_with("<!--") {
                self.skip_sequence("-->")?;
            } else if self.rest().starts_with("<?") {
                self.skip_sequence("?>")?;
            } else if self.rest().starts_with("<!") {
                self.skip_sequence(">")?;
            } else if self.rest().starts_with('<') {
                nodes.push(XmlNode::Element(self.parse_element()?));
            } else {
                let text = self.take_text()?;
                if !text.is_empty() {
                    nodes.push(XmlNode::Text(text));
                }
            }
        }
    }

    fn parse_element(&mut self) -> Result<XmlElement, AppError> {
        self.position += 1; // '<'
        let name = self.take_name()?;
        let mut attrs = Vec::new();
        loop {
            self.skip_whitespace();
            if self.rest().starts_with("/>") {
                self.position += 2;
                return Ok(XmlElement {
                    name,
                    attrs,
                    children: Vec::new(),
                });
            }
            if self.rest().starts_with('>') {
                self.position += 1;
                break;
            }
            let attr_name = self.take_name()?;
            self.skip_whitespace();
            if !self.rest().starts_with('=') {
                return Err(rtf_error("属性缺少等号"));
            }
            self.position += 1;
            self.skip_whitespace();
            let value = self.take_attribute_value()?;
            attrs.push((attr_name, value));
        }
        let children = self.parse_nodes()?;
        if !self.rest().starts_with("</") {
            return Err(rtf_error("元素缺少结束标签"));
        }
        self.position += 2;
        let closing = self.take_name()?;
        if closing != name {
            return Err(rtf_error("结束标签不匹配"));
        }
        self.skip_whitespace();
        if !self.rest().starts_with('>') {
            return Err(rtf_error("结束标签缺少 >"));
        }
        self.position += 1;
        Ok(XmlElement {
            name,
            attrs,
            children,
        })
    }

    fn take_name(&mut self) -> Result<String, AppError> {
        let start = self.position;
        let bytes = self.input.as_bytes();
        while self.position < bytes.len() {
            let byte = bytes[self.position];
            if byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-' | b'.') {
                self.position += 1;
            } else {
                break;
            }
        }
        if self.position == start {
            return Err(rtf_error("缺少标签名"));
        }
        Ok(self.input[start..self.position].to_owned())
    }

    fn take_attribute_value(&mut self) -> Result<String, AppError> {
        let bytes = self.input.as_bytes();
        let quote = match bytes.get(self.position) {
            Some(b'"') => b'"',
            Some(b'\'') => b'\'',
            _ => {
                let start = self.position;
                while self.position < bytes.len() {
                    let byte = bytes[self.position];
                    if byte.is_ascii_whitespace() || matches!(byte, b'>' | b'/') {
                        break;
                    }
                    self.position += 1;
                }
                return decode_xml_text(&self.input[start..self.position]);
            }
        };
        self.position += 1;
        let start = self.position;
        while self.position < bytes.len() && bytes[self.position] != quote {
            self.position += 1;
        }
        if self.position >= bytes.len() {
            return Err(rtf_error("属性值未闭合"));
        }
        let value = &self.input[start..self.position];
        self.position += 1;
        decode_xml_text(value)
    }

    fn take_text(&mut self) -> Result<String, AppError> {
        let start = self.position;
        let end = self
            .rest()
            .find('<')
            .map_or(self.input.len(), |offset| start + offset);
        self.position = end;
        decode_xml_text(&self.input[start..end])
    }
}

fn decode_xml_text(text: &str) -> Result<String, AppError> {
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        decoded.push_str(&rest[..index]);
        let entity = &rest[index..];
        let end = entity
            .find(';')
            .ok_or_else(|| rtf_error("字符实体缺少分号"))?;
        let name = &entity[1..end];
        let character = match name {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            other => decode_character_reference(other)?,
        };
        decoded.push(character);
        rest = &entity[end + 1..];
    }
    decoded.push_str(rest);
    Ok(decoded)
}

fn decode_character_reference(entity: &str) -> Result<char, AppError> {
    let code = if let Some(hex) = entity
        .strip_prefix("#x")
        .or_else(|| entity.strip_prefix("#X"))
    {
        u32::from_str_radix(hex, 16)
    } else if let Some(decimal) = entity.strip_prefix('#') {
        decimal.parse::<u32>()
    } else {
        return Err(rtf_error(format!("未知字符实体 &{entity};")));
    }
    .map_err(|_| rtf_error(format!("非法字符实体 &{entity};")))?;
    char::from_u32(code).ok_or_else(|| rtf_error(format!("非法码点 &{entity};")))
}

fn find_element<'a>(nodes: &'a [XmlNode], name: &str) -> Option<&'a XmlElement> {
    for node in nodes {
        if let XmlNode::Element(element) = node {
            if local_name(&element.name) == name {
                return Some(element);
            }
            if let Some(found) = find_element(&element.children, name) {
                return Some(found);
            }
        }
    }
    None
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn render_children(children: &[XmlNode]) -> Result<String, AppError> {
    let mut output = String::new();
    for child in children {
        match child {
            XmlNode::Text(text) if text.trim().is_empty() => {}
            XmlNode::Text(_) => return Err(rtf_error("元素外出现文本")),
            XmlNode::Element(element) => render_element(element, &mut output)?,
        }
    }
    Ok(output)
}

fn render_element(element: &XmlElement, output: &mut String) -> Result<(), AppError> {
    let name = local_name(&element.name);
    match name {
        "oMath" | "oMathPara" | "math" => output.push_str(&render_children(&element.children)?),
        "r" => render_run(element, output)?,
        "t" => render_text(element, output)?,
        "ctrlPr" => output.push_str("{\\mctrlPr}"),
        "mr" => {
            output.push_str("{\\mmr");
            output.push_str(&render_children(&element.children)?);
            output.push('}');
        }
        _ if RTF_ARGUMENTS.contains(&name) => {
            let _ = write!(output, "{{\\m{name}");
            output.push_str(&render_children(&element.children)?);
            output.push('}');
        }
        _ if RTF_OBJECTS.contains(&name) => render_object(name, element, output)?,
        _ if name.ends_with("Pr") => render_properties(name, element, output)?,
        _ if RTF_PROPERTIES.contains(&name) => render_property(name, element, output)?,
        _ => return Err(rtf_error(format!("未知元素 {name}"))),
    }
    Ok(())
}

fn render_object(name: &str, element: &XmlElement, output: &mut String) -> Result<(), AppError> {
    let _ = write!(output, "{{\\m{name}");
    let properties_name = format!("{name}Pr");
    let has_properties = element.children.iter().any(|child| {
        matches!(child, XmlNode::Element(inner) if local_name(&inner.name) == properties_name)
    });
    if !has_properties {
        let _ = write!(output, "{{\\m{properties_name}{{\\mctrlPr}}}}");
    }
    for child in &element.children {
        match child {
            XmlNode::Element(inner) if local_name(&inner.name) == properties_name => {
                render_properties(&properties_name, inner, output)?;
            }
            XmlNode::Element(inner) => render_element(inner, output)?,
            XmlNode::Text(text) if text.trim().is_empty() => {}
            XmlNode::Text(_) => return Err(rtf_error("公式对象内出现文本")),
        }
    }
    output.push('}');
    Ok(())
}

fn render_properties(
    name: &str,
    element: &XmlElement,
    output: &mut String,
) -> Result<(), AppError> {
    let _ = write!(output, "{{\\m{name}");
    let mut has_control = false;
    for child in &element.children {
        match child {
            XmlNode::Element(inner) => {
                let child_name = local_name(&inner.name);
                if child_name == "ctrlPr" {
                    if !has_control {
                        output.push_str("{\\mctrlPr}");
                        has_control = true;
                    }
                } else if RTF_PROPERTIES.contains(&child_name) {
                    render_property(child_name, inner, output)?;
                } else {
                    return Err(rtf_error(format!("未知属性 {child_name}")));
                }
            }
            XmlNode::Text(text) if text.trim().is_empty() => {}
            XmlNode::Text(_) => return Err(rtf_error("属性组内出现文本")),
        }
    }
    if !has_control {
        output.push_str("{\\mctrlPr}");
    }
    output.push('}');
    Ok(())
}

fn render_property(name: &str, element: &XmlElement, output: &mut String) -> Result<(), AppError> {
    let raw = attribute(element, "m:val").or_else(|| attribute(element, "val"));
    let value = match raw {
        Some(value) if RTF_BOOLEAN_PROPERTIES.contains(&name) => match value.as_str() {
            "1" => "on".to_owned(),
            "0" => "off".to_owned(),
            _ => value,
        },
        Some(value) => value,
        None if RTF_BOOLEAN_PROPERTIES.contains(&name) => "on".to_owned(),
        None => String::new(),
    };
    let _ = write!(output, "{{\\m{name}");
    if !value.is_empty() {
        output.push(' ');
        output.push_str(&escape_rtf(&value));
    }
    output.push('}');
    Ok(())
}

fn attribute(element: &XmlElement, name: &str) -> Option<String> {
    element
        .attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
}

fn render_run(element: &XmlElement, output: &mut String) -> Result<(), AppError> {
    output.push_str("{\\mr ");
    for child in &element.children {
        match child {
            XmlNode::Element(inner) => {
                let name = local_name(&inner.name);
                match name {
                    "rPr" => render_run_properties(inner, output)?,
                    "t" => render_text(inner, output)?,
                    _ => return Err(rtf_error(format!("未知 run 子元素 {name}"))),
                }
            }
            XmlNode::Text(text) if text.trim().is_empty() => {}
            XmlNode::Text(_) => return Err(rtf_error("run 内出现文本")),
        }
    }
    output.push('}');
    Ok(())
}

fn render_run_properties(element: &XmlElement, output: &mut String) -> Result<(), AppError> {
    for child in &element.children {
        let XmlNode::Element(inner) = child else {
            continue;
        };
        let name = local_name(&inner.name);
        match name {
            "nor" => {
                if attribute(inner, "m:val").as_deref() != Some("0") {
                    output.push_str("\\mnor ");
                }
            }
            "sty" => {
                let value = attribute(inner, "m:val").unwrap_or_default();
                let code = match value.as_str() {
                    "p" => 0,
                    "b" => 1,
                    "i" => 2,
                    "bi" => 3,
                    other => return Err(rtf_error(format!("未知字形 {other}"))),
                };
                let _ = write!(output, "\\msty{code} ");
            }
            "scr" => {
                let value = attribute(inner, "m:val").unwrap_or_default();
                let code = match value.as_str() {
                    "roman" => 0,
                    "script" => 1,
                    "fraktur" => 2,
                    "double-struck" => 3,
                    "sans-serif" => 4,
                    "monospace" => 5,
                    other => return Err(rtf_error(format!("未知字母表 {other}"))),
                };
                let _ = write!(output, "\\mscr{code} ");
            }
            other => return Err(rtf_error(format!("未知 run 属性 {other}"))),
        }
    }
    Ok(())
}

fn render_text(element: &XmlElement, output: &mut String) -> Result<(), AppError> {
    for child in &element.children {
        match child {
            XmlNode::Text(text) => output.push_str(&escape_rtf(text)),
            XmlNode::Element(_) => return Err(rtf_error("m:t 内出现子元素")),
        }
    }
    Ok(())
}

/// Escapes RTF control characters and encodes non-ASCII text as `\uN?`.
fn escape_rtf(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '{' => escaped.push_str("\\{"),
            '}' => escaped.push_str("\\}"),
            '\n' => escaped.push_str("\\line "),
            '\r' => {}
            character if character.is_ascii() => escaped.push(character),
            character => {
                let mut units = [0u16; 2];
                for unit in character.encode_utf16(&mut units) {
                    let signed = i32::from(*unit);
                    let signed = if signed > i32::from(i16::MAX) {
                        signed - 0x1_0000
                    } else {
                        signed
                    };
                    let _ = write!(escaped, "\\u{signed}?");
                }
            }
        }
    }
    escaped
}

/// Scans a normalized body against the three static tables.
#[must_use]
pub fn check_capability(body: &str) -> Coverage {
    let scan = scan(body);
    let mut blocked: Vec<&'static str> = Vec::new();
    let mut level = CoverageLevel::Core;
    for (name, class) in scan.commands.iter().chain(scan.environments.iter()) {
        match class {
            Class::Unsupported => return unsupported(blocked_with(&mut blocked, name)),
            Class::Extended | Class::Unlisted => {
                level = CoverageLevel::Extended;
                push_unique(&mut blocked, name);
            }
            Class::Core => {}
        }
    }
    if scan.deep_script || scan.loose_separator {
        level = CoverageLevel::Extended;
    }
    Coverage { level, blocked }
}

fn unsupported(blocked: Vec<&'static str>) -> Coverage {
    Coverage {
        level: CoverageLevel::Unsupported,
        blocked,
    }
}

fn blocked_with(blocked: &mut Vec<&'static str>, name: &'static str) -> Vec<&'static str> {
    push_unique(blocked, name);
    blocked.clone()
}

fn push_unique(blocked: &mut Vec<&'static str>, name: &'static str) {
    if !blocked.contains(&name) {
        blocked.push(name);
    }
}

fn reject_unsupported(body: &str) -> Result<(), AppError> {
    let coverage = check_capability(body);
    if coverage.level == CoverageLevel::Unsupported {
        return Err(AppError::new(
            "E302",
            MSG_UNSUPPORTED.replace("{commands}", &coverage.blocked.join(", ")),
        ));
    }
    Ok(())
}

struct Scan {
    commands: Vec<(&'static str, Class)>,
    environments: Vec<(&'static str, Class)>,
    deep_script: bool,
    loose_separator: bool,
}

fn scan(body: &str) -> Scan {
    let bytes = body.as_bytes();
    let mut scan = Scan {
        commands: Vec::new(),
        environments: Vec::new(),
        deep_script: false,
        loose_separator: false,
    };
    let mut depth = 0usize;
    let mut matrix_depth = 0i32;
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => {
                let start = index + 1;
                let mut end = start;
                while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
                    end += 1;
                }
                if end == start {
                    // `\\` is the row separator; only a matrix may use it.
                    if bytes.get(start) == Some(&b'\\') && matrix_depth == 0 {
                        scan.loose_separator = true;
                    }
                    index = start + 1;
                    continue;
                }
                let name = &body[start..end];
                if matches!(name, "begin" | "end") {
                    if let Some((environment, next)) = read_environment(body, end) {
                        let (label, class) = classify_environment(environment);
                        if name == "begin" {
                            if class == Class::Core {
                                matrix_depth += 1;
                            }
                            scan.environments.push((label, class));
                        } else if class == Class::Core {
                            matrix_depth = (matrix_depth - 1).max(0);
                        }
                        index = next;
                        continue;
                    }
                }
                let star = bytes.get(end) == Some(&b'*');
                scan.commands.push(classify_command(name, star));
                index = end;
            }
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            b'^' | b'_' => {
                if depth > 2 {
                    scan.deep_script = true;
                }
            }
            b'&' if matrix_depth == 0 => scan.loose_separator = true,
            _ => {}
        }
        index += 1;
    }
    scan
}

fn read_environment(body: &str, from: usize) -> Option<(&str, usize)> {
    let bytes = body.as_bytes();
    if bytes.get(from) != Some(&b'{') {
        return None;
    }
    let close = body[from..].find('}')? + from;
    Some((&body[from + 1..close], close + 1))
}

fn classify_command(name: &str, starred: bool) -> (&'static str, Class) {
    if name == "operatorname" && starred {
        return ("operatorname*", Class::Extended);
    }
    for candidate in CORE_COMMANDS {
        if *candidate == name {
            return (candidate, Class::Core);
        }
    }
    for candidate in EXTENDED_MARKERS {
        if *candidate == name {
            return (candidate, Class::Extended);
        }
    }
    for candidate in UNSUPPORTED_MARKERS {
        if *candidate == name {
            return (candidate, Class::Unsupported);
        }
    }
    (UNLISTED_COMMAND, Class::Unlisted)
}

fn classify_environment(name: &str) -> (&'static str, Class) {
    for candidate in CORE_ENVIRONMENTS {
        if *candidate == name {
            return (candidate, Class::Core);
        }
    }
    for candidate in EXTENDED_ENVIRONMENTS {
        if *candidate == name {
            return (candidate, Class::Extended);
        }
    }
    for candidate in UNSUPPORTED_ENVIRONMENTS {
        if *candidate == name {
            return (candidate, Class::Unsupported);
        }
    }
    (UNLISTED_COMMAND, Class::Unlisted)
}
