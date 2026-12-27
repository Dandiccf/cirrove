"""Permissive license choices shared by the Cargo and COPR checks."""

import re

PERMISSIVE = {
    "MIT", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause",
    "BSD-3-Clause", "BSD-1-Clause", "ISC", "Zlib", "Unlicense", "CC0-1.0",
    "MIT-0", "Unicode-3.0", "Unicode-DFS-2016", "CDLA-Permissive-2.0",
    "BSL-1.0", "0BSD", "OpenSSL",
}


def acceptable(expression):
    """SPDX expression -> bool, for the `OR`/`AND`/parentheses subset crates use."""
    if not isinstance(expression, str):
        return False
    expression = expression.replace("/", " OR ")
    if re.search(r"[^A-Za-z0-9.+()\s-]", expression):
        return False
    tokens = re.findall(r"\(|\)|[A-Za-z0-9.+-]+(?: WITH [A-Za-z0-9.+-]+)?", expression)

    def parse_or(pos):
        value, pos = parse_and(pos)
        while pos < len(tokens) and tokens[pos] == "OR":
            right, pos = parse_and(pos + 1)
            value = value or right
        return value, pos

    def parse_and(pos):
        value, pos = parse_atom(pos)
        while pos < len(tokens) and tokens[pos] == "AND":
            right, pos = parse_atom(pos + 1)
            value = value and right
        return value, pos

    def parse_atom(pos):
        if pos == len(tokens) or tokens[pos] in {")", "AND", "OR"}:
            raise ValueError("expected license")
        if tokens[pos] == "(":
            value, pos = parse_or(pos + 1)
            if pos == len(tokens) or tokens[pos] != ")":
                raise ValueError("expected closing parenthesis")
            return value, pos + 1
        return tokens[pos] in PERMISSIVE, pos + 1

    try:
        value, pos = parse_or(0)
    except ValueError:
        return False
    return value and pos == len(tokens)
