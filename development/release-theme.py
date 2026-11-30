"""Writes the release client's stylesheet: assets/playground/theme.css without the studio.

The studio is the development host's toolbar and scenario strip. Its rules (selectors that name a
`studio` class or attribute), its `--studio-*` custom properties and the comments about it, the
toolbar or the scenario strip are left out; every other rule is copied unchanged. The result must
not contain the words `studio`, `toolbar` or `scenario strip`.

Usage: py -3 development/release-theme.py SOURCE.css OUTPUT.css
"""

import sys


def split_top_level(text):
    """Splits CSS text into (prelude, body-or-None) items: rules, at-rules and comments.

    A comment is returned as ("/*...*/", None). A block item is returned as (prelude, inner),
    where `inner` is the text between its braces. A statement ending in `;` has no body.
    """
    items = []
    index = 0
    length = len(text)
    prelude_start = 0
    while index < length:
        if text.startswith("/*", index):
            end = text.index("*/", index) + 2
            before = text[prelude_start:index].strip()
            if before:
                items.append((before, None))
            items.append((text[index:end], None))
            index = end
            prelude_start = end
        elif text[index] in "\"'":
            quote = text[index]
            index += 1
            while text[index] != quote:
                index += 2 if text[index] == "\\" else 1
            index += 1
        elif text[index] == "{":
            depth = 1
            start = index + 1
            index += 1
            while depth:
                if text.startswith("/*", index):
                    index = text.index("*/", index) + 2
                    continue
                if text[index] in "\"'":
                    quote = text[index]
                    index += 1
                    while text[index] != quote:
                        index += 2 if text[index] == "\\" else 1
                elif text[index] == "{":
                    depth += 1
                elif text[index] == "}":
                    depth -= 1
                index += 1
            items.append((text[prelude_start : start - 1].strip(), text[start : index - 1]))
            prelude_start = index
        elif text[index] == ";":
            index += 1
            items.append((text[prelude_start:index].strip(), None))
            prelude_start = index
        else:
            index += 1
    tail = text[prelude_start:].strip()
    if tail:
        items.append((tail, None))
    return items


def filter_declarations(body):
    """Drops the `--studio-*` custom property declarations of a rule's body."""
    kept = [
        line
        for line in body.split("\n")
        if not line.strip().startswith("--studio-")
    ]
    return "\n".join(kept)


def render(items, depth=0):
    """Writes the items back, without the studio."""
    out = []
    for prelude, body in items:
        if body is None:
            if "studio" in prelude:
                continue
            out.append(prelude)
            continue
        if "studio" in prelude:
            continue
        if prelude.startswith(("@media", "@supports")):
            inner = render(split_top_level(body), depth + 1)
            if inner.strip():
                out.append(prelude + " {\n" + inner + "\n}")
            continue
        out.append(prelude + " {" + filter_declarations(body) + "}")
    return "\n".join(out)


def studio_values(text):
    """The `--studio-*` custom properties declared in the stylesheet, by name."""
    values = {}
    for line in text.split("\n"):
        stripped = line.strip()
        if stripped.startswith("--studio-") and ":" in stripped and stripped.endswith(";"):
            name, value = stripped[:-1].split(":", 1)
            values[name.strip()] = value.strip()
    return values


def mentions_development_ui(comment):
    """Whether a comment is about the development host's studio, toolbar or scenario strip."""
    lowered = comment.lower()
    return any(word in lowered for word in ("studio", "toolbar", "scenario strip", "scenario's"))


def drop_studio_comments(text):
    """Removes every comment that mentions the studio."""
    out = []
    index = 0
    while index < len(text):
        if text.startswith("/*", index):
            end = text.index("*/", index) + 2
            if not mentions_development_ui(text[index:end]):
                out.append(text[index:end])
            index = end
        else:
            out.append(text[index])
            index += 1
    return "".join(out)


def main():
    source, output = sys.argv[1], sys.argv[2]
    with open(source, encoding="utf-8", newline="") as handle:
        text = handle.read().replace("\r\n", "\n")
    values = studio_values(text)
    text = drop_studio_comments(text)
    result = render(split_top_level(text)) + "\n"
    # A rule that is not the studio's may still use one of its sizes: the value is written in.
    for name, value in values.items():
        result = result.replace("var(" + name + ")", value)
    for word in ("studio", "toolbar", "scenario strip"):
        if word in result.lower():
            sys.exit("the release stylesheet still mentions the " + word)
    with open(output, "w", encoding="utf-8", newline="\n") as handle:
        handle.write(result)


if __name__ == "__main__":
    main()
