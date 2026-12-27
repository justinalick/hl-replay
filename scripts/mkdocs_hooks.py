"""MkDocs hook: point links that leave docs/ at the file on GitHub.

The docs are written to read on GitHub, where ``../DESIGN.md`` works. On
the site that target does not exist, so the hook rewrites such a link to
the repository URL and ``mkdocs build --strict`` still fails on any link
that is broken inside docs/.
"""

import posixpath
import re

REPO = "https://github.com/justinalick/hyperghost/blob/main/"
_LINK = re.compile(r"\]\((\.\./[^)\s#]+)(#[^)\s]*)?\)")


def on_page_markdown(markdown, page, **kwargs):
    base = posixpath.dirname("docs/" + page.file.src_uri)

    def fix(m):
        target = posixpath.normpath(posixpath.join(base, m.group(1)))
        if target.startswith("docs/") or target.startswith(".."):
            return m.group(0)
        return f"]({REPO}{target}{m.group(2) or ''})"

    return _LINK.sub(fix, markdown)
