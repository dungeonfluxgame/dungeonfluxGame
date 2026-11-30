//! Reading the client's two scripts as the browser does: the page's `<script>` elements and the
//! loader's ES module statements, tokenized, so what a package claims is what its code says and not
//! what a substring of its text happens to mention.
//!
//! It is not a JavaScript engine: it splits source into tokens (identifiers, string literals,
//! punctuation) skipping comments, strings, template literals and regular expression literals, and
//! answers the few questions the package check asks of them.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// How deep template literals may nest in a script this reads.
const MAXIMUM_TEMPLATE_DEPTH: usize = 8;

/// The elements whose content a browser never runs as script: a `<script>` tag inside one is text
/// or an inert template, not a script.
const INERT_CONTAINERS: [&str; 8] = [
    "template", "noscript", "style", "textarea", "title", "xmp", "noembed", "noframes",
];

/// One token of a script that matters to the questions below.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Token {
    /// A name or keyword.
    Name(String),
    /// A string literal's text (no escapes resolved: the names asked about have none).
    Text(String),
    /// A single punctuation character.
    Mark(char),
}

fn is_name_start(character: char) -> bool {
    character.is_alphabetic() || character == '_' || character == '$'
}

fn is_name_part(character: char) -> bool {
    is_name_start(character) || character.is_ascii_digit()
}

/// Whether a `/` after `previous` starts a regular expression and not a division.
fn starts_expression(previous: Option<&Token>) -> bool {
    match previous {
        None => true,
        Some(Token::Mark(mark)) => !matches!(mark, ')' | ']' | '}'),
        Some(Token::Name(name)) => matches!(
            name.as_str(),
            "return" | "typeof" | "case" | "do" | "else" | "in" | "of" | "void" | "delete"
        ),
        Some(Token::Text(_)) => false,
    }
}

/// Splits `source` into tokens. A template literal, a comment and a regular expression leave no
/// token (a template's substitutions are skipped with it); an unterminated string or comment is
/// refused, with where it began.
pub(super) fn tokenize(source: &str) -> Result<Vec<Token>, String> {
    let characters: Vec<char> = source.chars().collect();
    let mut tokens: Vec<Token> = Vec::new();
    let mut at = 0;
    while at < characters.len() {
        let character = characters[at];
        let next = characters.get(at + 1).copied();
        if character.is_whitespace() {
            at += 1;
        } else if character == '/' && next == Some('/') {
            while at < characters.len() && characters[at] != '\n' {
                at += 1;
            }
        } else if character == '/' && next == Some('*') {
            let end = (at + 2..characters.len().saturating_sub(1))
                .find(|&index| characters[index] == '*' && characters[index + 1] == '/')
                .ok_or_else(|| format!("a comment at {at} never ends"))?;
            at = end + 2;
        } else if character == '\'' || character == '"' {
            let mut text = String::new();
            let mut index = at + 1;
            loop {
                match characters.get(index) {
                    None | Some('\n') => return Err(format!("a string at {at} never ends")),
                    Some('\\') => {
                        text.push('\\');
                        if let Some(escaped) = characters.get(index + 1) {
                            text.push(*escaped);
                        }
                        index += 2;
                    }
                    Some(&closing) if closing == character => break,
                    Some(&other) => {
                        text.push(other);
                        index += 1;
                    }
                }
            }
            tokens.push(Token::Text(text));
            at = index + 1;
        } else if character == '`' {
            at = skip_template(&characters, at, 0)?;
        } else if character == '/' && starts_expression(tokens.last()) {
            at = skip_expression_literal(&characters, at)?;
        } else if is_name_start(character) {
            let end = (at..characters.len())
                .find(|&index| !is_name_part(characters[index]))
                .unwrap_or(characters.len());
            tokens.push(Token::Name(characters[at..end].iter().collect()));
            at = end;
        } else if character.is_ascii_digit() {
            // A number is no token the questions need: it is skipped with its digits and letters.
            while at < characters.len() && (is_name_part(characters[at]) || characters[at] == '.') {
                at += 1;
            }
        } else {
            tokens.push(Token::Mark(character));
            at += 1;
        }
    }
    Ok(tokens)
}

/// The index after the template literal that begins at `start`, substitutions included.
fn skip_template(characters: &[char], start: usize, depth: usize) -> Result<usize, String> {
    if depth > MAXIMUM_TEMPLATE_DEPTH {
        return Err(format!(
            "templates at {start} nest deeper than {MAXIMUM_TEMPLATE_DEPTH}"
        ));
    }
    let mut index = start + 1;
    while let Some(&character) = characters.get(index) {
        match character {
            '\\' => index += 2,
            '`' => return Ok(index + 1),
            '$' if characters.get(index + 1) == Some(&'{') => {
                let mut braces = 1;
                index += 2;
                while braces > 0 {
                    match characters.get(index) {
                        None => return Err(format!("a template at {start} never ends")),
                        Some('{') => braces += 1,
                        Some('}') => braces -= 1,
                        Some('`') => {
                            index = skip_template(characters, index, depth + 1)?;
                            continue;
                        }
                        Some(_) => {}
                    }
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    Err(format!("a template at {start} never ends"))
}

/// The index after the regular expression literal that begins at `start`.
fn skip_expression_literal(characters: &[char], start: usize) -> Result<usize, String> {
    let mut index = start + 1;
    let mut in_class = false;
    while let Some(&character) = characters.get(index) {
        match character {
            '\\' => index += 1,
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => {
                index += 1;
                while characters
                    .get(index)
                    .is_some_and(|flag| flag.is_alphabetic())
                {
                    index += 1;
                }
                return Ok(index);
            }
            '\n' => break,
            _ => {}
        }
        index += 1;
    }
    Err(format!("a regular expression at {start} never ends"))
}

fn name(token: Option<&Token>) -> Option<&str> {
    match token {
        Some(Token::Name(name)) => Some(name),
        _ => None,
    }
}

/// The module specifiers `tokens` load, as a loader or a page states them: `import ... from "x"`,
/// `import "x"`, `import("x")` and `export ... from "x"`, in order, with whether each is dynamic.
pub(super) fn specifiers(tokens: &[Token]) -> Vec<(String, bool)> {
    let mut found = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let Token::Name(keyword) = token else {
            continue;
        };
        let after = tokens.get(index + 1);
        match keyword.as_str() {
            "import" if after == Some(&Token::Mark('.')) => {}
            "import" if after == Some(&Token::Mark('(')) => {
                if let Some(Token::Text(specifier)) = tokens.get(index + 2) {
                    found.push((specifier.clone(), true));
                } else {
                    found.push((String::new(), true));
                }
            }
            "import" => {
                if let Some(Token::Text(specifier)) = after {
                    found.push((specifier.clone(), false));
                } else if let Some(position) = tokens[index..]
                    .iter()
                    .position(|candidate| *candidate == Token::Name("from".to_owned()))
                    && let Some(Token::Text(specifier)) = tokens.get(index + position + 1)
                {
                    found.push((specifier.clone(), false));
                } else {
                    found.push((String::new(), false));
                }
            }
            "from" => {
                // `export ... from "x"`: a `from` clause that no `import` statement owns.
                if let Some(Token::Text(specifier)) = after
                    && !tokens[..index]
                        .iter()
                        .rev()
                        .take_while(|candidate| **candidate != Token::Mark(';'))
                        .any(|candidate| *candidate == Token::Name("import".to_owned()))
                {
                    found.push((specifier.clone(), false));
                }
            }
            _ => {}
        }
    }
    found
}

/// Whether `code` (the bodies the default export runs) fetches `module` next to itself:
/// `new URL("<module>", import.meta.url)`.
pub(super) fn fetches(code: &[&[Token]], module: &str) -> bool {
    let expected = [
        Token::Name("new".to_owned()),
        Token::Name("URL".to_owned()),
        Token::Mark('('),
        Token::Text(module.to_owned()),
        Token::Mark(','),
        Token::Name("import".to_owned()),
        Token::Mark('.'),
        Token::Name("meta".to_owned()),
        Token::Mark('.'),
        Token::Name("url".to_owned()),
        Token::Mark(')'),
    ];
    code.iter().any(|body| {
        body.windows(expected.len())
            .any(|window| window == expected)
    })
}

/// The index of the mark that closes the `opening` mark at `open` (`{` with `}`, `(` with `)`).
fn closing_mark(tokens: &[Token], open: usize, opening: char, closing: char) -> Option<usize> {
    let mut depth = 0_usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::Mark(mark) if *mark == opening => depth += 1,
            Token::Mark(mark) if *mark == closing => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// The index of the `}` that closes the `{` at `open`.
fn closing_brace(tokens: &[Token], open: usize) -> Option<usize> {
    closing_mark(tokens, open, '{', '}')
}

/// The binding the module exports as default: `export { x as default }`, `export default x` or
/// `export default [async] function x(`. An anonymous default (an arrow, a nameless function) is
/// none: `wasm-bindgen` never writes one.
fn default_binding(tokens: &[Token]) -> Option<&str> {
    tokens.iter().enumerate().find_map(|(index, token)| {
        if *token != Token::Name("export".to_owned()) {
            return None;
        }
        match tokens.get(index + 1)? {
            Token::Name(word) if word == "default" => {
                let mut at = index + 2;
                if name(tokens.get(at)) == Some("async") {
                    at += 1;
                }
                if name(tokens.get(at)) == Some("function") {
                    at += 1;
                }
                name(tokens.get(at)).filter(|binding| *binding != "function")
            }
            Token::Mark('{') => {
                let list = &tokens[index + 2..];
                let end = list
                    .iter()
                    .position(|candidate| *candidate == Token::Mark('}'))
                    .unwrap_or(list.len());
                list[..end].windows(3).find_map(|triple| match triple {
                    [
                        Token::Name(binding),
                        Token::Name(word),
                        Token::Name(exported),
                    ] if word == "as" && exported == "default" => Some(binding.as_str()),
                    _ => None,
                })
            }
            _ => None,
        }
    })
}

/// The functions the module declares (`function name(..) { .. }`, at any depth), each with the
/// token range of its body.
fn declared_functions(tokens: &[Token]) -> HashMap<&str, Vec<Range<usize>>> {
    let mut functions: HashMap<&str, Vec<Range<usize>>> = HashMap::new();
    for (index, token) in tokens.iter().enumerate() {
        if *token != Token::Name("function".to_owned()) {
            continue;
        }
        let (Some(Token::Name(binding)), Some(Token::Mark('('))) =
            (tokens.get(index + 1), tokens.get(index + 2))
        else {
            continue;
        };
        let Some(parameters_end) = closing_mark(tokens, index + 2, '(', ')') else {
            continue;
        };
        if tokens.get(parameters_end + 1) != Some(&Token::Mark('{')) {
            continue;
        }
        if let Some(body_end) = closing_brace(tokens, parameters_end + 1) {
            functions
                .entry(binding.as_str())
                .or_default()
                .push(parameters_end + 2..body_end);
        }
    }
    functions
}

/// The code that runs when the page runs the module's default export: the body of the function
/// exported as default and of every function declared in the module that it calls, transitively.
/// Empty when the default export is no declared function.
pub(super) fn default_export_code(tokens: &[Token]) -> Vec<&[Token]> {
    let Some(binding) = default_binding(tokens) else {
        return Vec::new();
    };
    let functions = declared_functions(tokens);
    let mut code = Vec::new();
    let mut seen = HashSet::new();
    let mut waiting = vec![binding];
    while let Some(function) = waiting.pop() {
        if !seen.insert(function) {
            continue;
        }
        for body in functions.get(function).into_iter().flatten() {
            for index in body.clone() {
                if let Token::Name(called) = &tokens[index]
                    && tokens.get(index + 1) == Some(&Token::Mark('('))
                    && tokens[index - 1] != Token::Mark('.')
                    && let Some((declared, _)) = functions.get_key_value(called.as_str())
                {
                    waiting.push(declared);
                }
            }
            code.push(&tokens[body.clone()]);
        }
    }
    code
}

/// Whether `code` calls `wasm.<export>(`: the loader runs that export of the instance.
pub(super) fn calls_export(code: &[&[Token]], export: &str) -> bool {
    code.iter().any(|body| {
        body.windows(4).any(|window| {
            window[0] == Token::Name("wasm".to_owned())
                && window[1] == Token::Mark('.')
                && window[2] == Token::Name(export.to_owned())
                && window[3] == Token::Mark('(')
        })
    })
}

/// The object the key `"<module>"` is given: written in place (`"<module>": { .. }`) or named
/// (`"<module>": import0`, with `const import0 = { .. }` before it). The range of its tokens
/// between the braces.
fn registered_object<'a>(tokens: &'a [Token], module: &str) -> Option<&'a [Token]> {
    let key = tokens.windows(2).position(|pair| {
        pair[0] == Token::Text(module.to_owned()) && pair[1] == Token::Mark(':')
    })?;
    let open = match tokens.get(key + 2)? {
        Token::Mark('{') => key + 2,
        Token::Name(binding) => {
            let declaration = tokens[..key].windows(4).rposition(|window| {
                matches!(&window[0], Token::Name(keyword)
                    if matches!(keyword.as_str(), "const" | "let" | "var"))
                    && window[1] == Token::Name(binding.clone())
                    && window[2] == Token::Mark('=')
                    && window[3] == Token::Mark('{')
            })?;
            declaration + 3
        }
        _ => return None,
    };
    let close = closing_brace(tokens, open)?;
    Some(&tokens[open + 1..close])
}

/// The functions `code` (the bodies the default export runs) registers under the import module
/// name `module`: the properties of the object that key is given whose value is a function
/// (`name: function`, an arrow or a method), at that object's own level. A property of any other
/// object, of an object built where the default export does not run, or whose value is anything
/// else, is not among them.
pub(super) fn defined_imports(code: &[&[Token]], module: &str) -> Vec<String> {
    code.iter()
        .filter_map(|body| registered_object(body, module))
        .flat_map(object_functions)
        .collect()
}

/// The properties of the object whose tokens (between its braces) are `object` whose value is a
/// function, at that object's own level.
fn object_functions(object: &[Token]) -> Vec<String> {
    let mut names = Vec::new();
    let mut depth = 0_usize;
    for (index, token) in object.iter().enumerate() {
        match token {
            Token::Mark('{' | '(' | '[') => depth += 1,
            Token::Mark('}' | ')' | ']') => depth = depth.saturating_sub(1),
            Token::Name(text) | Token::Text(text) if depth == 0 => {
                let opens = |mark: char| object.get(index + 1) == Some(&Token::Mark(mark));
                let at_start = index == 0 || object[index - 1] == Token::Mark(',');
                let function_valued = at_start
                    && opens(':')
                    && match object.get(index + 2) {
                        Some(Token::Name(word)) => word == "function" || word == "async",
                        Some(Token::Mark('(')) => true,
                        _ => false,
                    };
                if function_valued || (at_start && opens('(')) {
                    names.push(text.clone());
                }
            }
            _ => {}
        }
    }
    names
}

/// What the loader does with `wasm.<name>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Use {
    /// `wasm.name(`: it must be a function.
    Called,
    /// `wasm.name.buffer`: it must be a memory.
    Memory,
    /// Anything else: only that it exists.
    Read,
}

/// The names `wasm.<name>` the module's script reads from the instance's exports, with how.
pub(super) fn used_exports(tokens: &[Token]) -> Vec<(String, Use)> {
    tokens
        .windows(5)
        .filter_map(|window| match window {
            [
                Token::Name(object),
                Token::Mark('.'),
                Token::Name(property),
                after,
                third,
            ] if object == "wasm" => {
                let how = match (after, third) {
                    (Token::Mark('('), _) => Use::Called,
                    (Token::Mark('.'), Token::Name(member)) if member == "buffer" => Use::Memory,
                    _ => Use::Read,
                };
                Some((property.clone(), how))
            }
            _ => None,
        })
        .collect()
}

/// Whether `code` (the bodies the default export runs) fetches and instantiates: a call of the
/// global `fetch(` (not a method of the same name) and a call of `WebAssembly.instantiate*(` or
/// `WebAssembly.compile*(`, not only a mention of either or the construction of the module's URL.
pub(super) fn instantiates(code: &[&[Token]]) -> bool {
    let fetched = code.iter().any(|body| {
        body.windows(2).enumerate().any(|(index, pair)| {
            pair[0] == Token::Name("fetch".to_owned())
                && pair[1] == Token::Mark('(')
                && (index == 0 || body[index - 1] != Token::Mark('.'))
        })
    });
    let instantiated = code.iter().any(|body| {
        body.windows(4).any(|window| {
            window[0] == Token::Name("WebAssembly".to_owned())
                && window[1] == Token::Mark('.')
                && matches!(&window[2], Token::Name(call)
                    if call.starts_with("instantiate") || call.starts_with("compile"))
                && window[3] == Token::Mark('(')
        })
    });
    fetched && instantiated
}

/// One `<script>` element of a page: whether it is a module, its `src` attribute and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ScriptElement {
    pub(super) module: bool,
    pub(super) source: Option<String>,
    pub(super) text: String,
}

/// How many tags named `element` open, less how many close, in `text` (lowercased).
fn open_count(text: &str, element: &str) -> isize {
    let tags = |prefix: &str| {
        let tag = format!("{prefix}{element}");
        text.match_indices(&tag)
            .filter(|(at, _)| {
                text[at + tag.len()..]
                    .chars()
                    .next()
                    .is_none_or(|after| after.is_whitespace() || after == '>' || after == '/')
            })
            .count()
    };
    tags("<").cast_signed() - tags("</").cast_signed()
}

/// The `<script>` elements of `page` a browser runs, in order: one inside an HTML comment or an
/// inert element (`INERT_CONTAINERS`, a `<template>` among them) is none. A tag is read by its
/// attributes; the element's text runs to the next `</script`.
pub(super) fn script_elements(page: &str) -> Vec<ScriptElement> {
    let lowered = page.to_ascii_lowercase();
    let mut elements = Vec::new();
    let mut from = 0;
    // How deep each inert element is open at `from`.
    let mut inert = [0_isize; INERT_CONTAINERS.len()];
    while let Some(found) = lowered[from..].find("<script") {
        let start = from + found;
        for (depth, element) in inert.iter_mut().zip(INERT_CONTAINERS) {
            *depth += open_count(&lowered[from..start], element);
        }
        // A comment that opens before this tag and has not closed hides it.
        if let Some(comment) = lowered[from..start].rfind("<!--")
            && !lowered[from + comment..start].contains("-->")
        {
            from = lowered[start..]
                .find("-->")
                .map_or(page.len(), |end| start + end + 3);
            continue;
        }
        let after_name = start + "<script".len();
        // `<scripts>` or `<script-x>` is another element.
        if lowered[after_name..]
            .chars()
            .next()
            .is_some_and(|character| !(character.is_whitespace() || character == '>'))
        {
            from = after_name;
            continue;
        }
        let Some(tag_end) = lowered[after_name..].find('>') else {
            break;
        };
        let attributes = &page[after_name..after_name + tag_end];
        let text_start = after_name + tag_end + 1;
        let text_end = lowered[text_start..]
            .find("</script")
            .map_or(page.len(), |closing| text_start + closing);
        if inert.iter().all(|depth| *depth <= 0) {
            elements.push(ScriptElement {
                module: attribute(attributes, "type").is_some_and(|kind| kind == "module"),
                source: attribute(attributes, "src"),
                text: page[text_start..text_end].to_owned(),
            });
        }
        from = text_end;
    }
    elements
}

/// The value of attribute `wanted` in a tag's attribute text, quoted or bare.
fn attribute(attributes: &str, wanted: &str) -> Option<String> {
    let characters: Vec<char> = attributes.chars().collect();
    let mut at = 0;
    while at < characters.len() {
        while at < characters.len() && (characters[at].is_whitespace() || characters[at] == '/') {
            at += 1;
        }
        let begin = at;
        while at < characters.len() && !characters[at].is_whitespace() && characters[at] != '=' {
            at += 1;
        }
        let key: String = characters[begin..at].iter().collect();
        let mut value = String::new();
        if characters.get(at) == Some(&'=') {
            at += 1;
            match characters.get(at) {
                Some(&quote) if quote == '"' || quote == '\'' => {
                    at += 1;
                    while at < characters.len() && characters[at] != quote {
                        value.push(characters[at]);
                        at += 1;
                    }
                    at += 1;
                }
                _ => {
                    while at < characters.len() && !characters[at].is_whitespace() {
                        value.push(characters[at]);
                        at += 1;
                    }
                }
            }
        }
        if key.eq_ignore_ascii_case(wanted) {
            return Some(value);
        }
    }
    None
}

/// Whether `binding()` is called with no argument as a statement that always runs: at the
/// script's top level or inside a `try` block, not under `if`, a function, a loop or a callback.
/// With no argument the loader fetches the module it was built with, next to itself.
fn runs_unconditionally(tokens: &[Token], binding: &str) -> bool {
    // Each open `{`: true when it is a `try` block, which the script runs.
    let mut blocks: Vec<bool> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Mark('{') => {
                blocks.push(index > 0 && tokens[index - 1] == Token::Name("try".to_owned()));
            }
            Token::Mark('}') => {
                blocks.pop();
            }
            Token::Name(name)
                if name == binding
                    && tokens.get(index + 1) == Some(&Token::Mark('('))
                    && tokens.get(index + 2) == Some(&Token::Mark(')')) =>
            {
                let start = if index > 0 && tokens[index - 1] == Token::Name("await".to_owned()) {
                    index - 1
                } else {
                    index
                };
                let statement_start = start == 0
                    || matches!(&tokens[start - 1], Token::Mark(';' | '}'))
                    || (tokens[start - 1] == Token::Mark('{') && blocks.last() == Some(&true));
                if blocks.iter().all(|try_block| *try_block) && statement_start {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether the module `module` (the boot file's text) loads `specifier` and then runs what it
/// exports as default, with no argument: `import init from "<specifier>"; await init()` or
/// `const { default: init } = await import("<specifier>"); await init()`.
pub(super) fn module_runs(module: &str, specifier: &str) -> bool {
    let Ok(tokens) = tokenize(module) else {
        return false;
    };
    if !specifiers(&tokens)
        .iter()
        .any(|(found, _)| found == specifier)
    {
        return false;
    }
    let called = |binding: &str| runs_unconditionally(&tokens, binding);
    // `{ default: init }` or `import init from`: the binding that is then called.
    let destructured = tokens.windows(3).any(|triple| {
        triple[0] == Token::Name("default".to_owned())
            && triple[1] == Token::Mark(':')
            && matches!(&triple[2], Token::Name(binding) if called(binding))
    });
    let imported = tokens.windows(3).any(|triple| {
        triple[0] == Token::Name("import".to_owned())
            && matches!(&triple[1], Token::Name(binding) if called(binding))
            && triple[2] == Token::Name("from".to_owned())
    });
    let member = tokens.windows(4).any(|window| {
        window[0] == Token::Mark('.')
            && window[1] == Token::Name("default".to_owned())
            && window[2] == Token::Mark('(')
            && window[3] == Token::Mark(')')
    });
    destructured || imported || member
}

/// Whether `page` boots only through the external module script at `boot`: it has exactly one
/// script a browser runs, a module loaded by that `src`, and no inline script at all, so a page
/// served under `script-src 'self'` runs it and nothing else.
pub(super) fn page_boots(page: &str, boot: &str) -> bool {
    matches!(
        script_elements(page).as_slice(),
        [element] if element.module
            && element.source.as_deref() == Some(boot)
            && element.text.trim().is_empty()
    )
}
