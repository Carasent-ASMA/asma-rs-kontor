"""Invisible code points refused in workflow pack text."""

import re
import unicodedata


_HIDDEN = re.compile(
    "[\u00ad\u034f\u061c\u180e\u200b-\u200f\u202a-\u202e"
    "\u2060-\u2064\u2066-\u206f\ufeff]"
)


def hidden_character_errors(label: str, text: str) -> list[str]:
    """Name hidden characters without printing the surrounding text."""
    errors = []
    omitted = 0
    # Lines and columns refer to the source, with columns counted in code points.
    for line_number, line in enumerate(text.split("\n"), 1):
        for match in _HIDDEN.finditer(line):
            if len(errors) == 10:
                omitted += 1
                continue
            char = match[0]
            errors.append(
                f"{label}:{line_number}:{match.start() + 1}: hidden character "
                f"U+{ord(char):04X} {unicodedata.name(char, 'UNNAMED')}"
            )
    if omitted:
        errors.append(f"{label}: {omitted} additional hidden character(s)")
    return errors
