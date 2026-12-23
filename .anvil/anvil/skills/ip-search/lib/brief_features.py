"""Parse a thread ``BRIEF.md`` into its inventive-feature inventory.

The provisional / non-provisional inventor brief (see
``anvil/skills/ip-uspto-provisional/examples/acme-widget-prov/``) carries a
``## §3 — Inventive features`` section whose entries are numbered
``3.1``/``3.2``/... and usually open with a bolded label::

    ## §3 — Inventive features (the disclosure denominator)

    3.1 **Split-path excitation network.** The bridge supply is divided
    into a constant-current leg and a PTAT leg ...

The non-provisional intake (``ip-uspto-intake``) writes the same inventory
in another shape: a ``## 3. Key inventive features`` heading over a plain
bullet list, one labelled sentence per bullet::

    ## 3. Key inventive features

    - Split-path excitation network: the bridge supply is divided into a
      constant-current leg and a PTAT leg ...

Numbered entries are feature IDs and keep their numbers across ordinary
supporting bullets. A decimal that merely opens an item's text — a
measurement, or a wrapped sentence — is not an ID, so a list without IDs
is read from its top-level bullets, numbered ``3.1``/``3.2``/... in
document order — the ids ``ip-uspto`` itself cites a brief's features
by. In an intake bullet, a leading measurement is part of the text.
A capitalised word ("3.4 Isolation slot") or a bold name ("3.4
**eFuse trim**", "3.4 **eFuse**") can open a label; a bolded unit ("3.3
**V DC**", "3.3 **m/s**") is a measurement. Two such labels establish
numbering, and neighbouring numbered entries then help distinguish an ID
such as "3.4 pH compensation", "3.4 10-bit ADC" or "3.4 RPM governor
regulates the spindle" from a measurement ("3.3 RPM is the minimum
speed") or a decimal at the beginning of a wrapped line. A unit written
with a capital ("3.3 MHz-wide", "3.3 RPM", "3.3 Vdc") is not such a
label and establishes nothing. Where neither reading is established,
every bullet stays a feature with its text whole. The heading's spelling
never decides between the two.

That inventory is the *disclosure denominator* the ``s112`` critic already
scores against, so it is also the right denominator for a prior-art search:
one query per inventive feature, and a per-feature relevance note on every
reference the search returns.

Everything here is a pure function of the brief text — no network, no
writes, no filesystem beyond reading the brief itself. Parsing is
deliberately forgiving: a brief with no recognised feature section still
yields features (whole-document numbered-entry scan), and a brief with no
numbered entries at all degrades to a single feature derived from the
frontmatter ``title``. A brief that yields nothing usable raises
:class:`BriefFeatureError` so the caller can tell the operator to pass
``--query`` explicitly rather than silently searching for nothing.
"""

from __future__ import annotations

import re
from collections import Counter
from dataclasses import dataclass, field
from itertools import pairwise
from pathlib import Path
from typing import List, Optional, Sequence


class BriefFeatureError(Exception):
    """The brief could not be parsed into any usable feature."""


# ---------------------------------------------------------------------------
# Term extraction vocabulary
# ---------------------------------------------------------------------------

# Function words plus the patent-drafting boilerplate that carries no
# discriminating signal in a corpus query. Kept deliberately narrow: real
# technical adjectives ("high", "thermal", "passive") are NOT stopped —
# frequency ranking is what demotes weak terms, not this list.
_STOPWORDS = frozenset(
    """
    a about above across after again against all almost along also although
    always among an and another any anything are around as at be because been
    before behind being below beside besides between beyond both but by can
    cannot could did do does doing done down during each either else enough
    etc even ever every everything except far few for from further get gets
    give given had has have having he her here hers him his how however i if
    in inside instead into is it its itself just keep kept last least less
    let like made make makes making many may maybe me might more most much
    must my near need needs neither never next no nor not nothing now of off
    often on once one only onto or other others our out over own per perhaps
    put rather same see seen several shall she should since so some something
    still such take taken than that the their them themselves then there
    therefore these they thing things this those though through throughout
    thus to together too toward under unless until up upon us use used uses
    using usually very via was way we well were what when where whether which
    while who whom whose why will with within without would yet you your
    apparatus assembly comprising configured device embodiment embodiments
    exemplary further herein invention inventive method methods present
    preferably preferred said system systems thereof thereto whereby wherein
    accordance according aspect aspects disclosure implementation
    implementations technique techniques approach approaches
    """.split()
)

# Ordinals and bare quantity words that survive tokenization but never
# discriminate between patents.
_WEAK_TERMS = frozenset(
    """
    first second third fourth fifth sixth one two three four five six seven
    eight nine ten new novel improved general generic simple basic overall
    various certain typical typically
    """.split()
)

_MIN_TERM_LEN = 3
_DEFAULT_MAX_TERMS = 10


@dataclass
class Feature:
    """One inventive feature drawn from the brief.

    ``ident`` is the brief's own numbering (``"3.1"``), or a synthetic
    ``"q1"`` / ``"title"`` identifier for the fallback paths. ``label`` is
    the bolded heading when the brief supplies one, else a truncated first
    sentence. ``terms`` is the deterministic, ranked query vocabulary.
    """

    ident: str
    label: str
    text: str
    terms: List[str] = field(default_factory=list)

    @property
    def display(self) -> str:
        return f"{self.ident} ({self.label})" if self.label else self.ident


# ---------------------------------------------------------------------------
# Frontmatter + section slicing
# ---------------------------------------------------------------------------

_FRONTMATTER_RE = re.compile(r"\A---\s*\n(.*?)\n---\s*\n", re.DOTALL)
_TITLE_RE = re.compile(r"^title:\s*(.+?)\s*$", re.MULTILINE)

# "## §3 — Inventive features", "## 3. Inventive features",
# "## Inventive features (the disclosure denominator)", and the
# non-provisional intake's "## 3. Key inventive features" all match. The
# spelling does not choose the grammar; the section's content does.
_FEATURE_HEADING_RE = re.compile(
    r"^#{1,6}\s*(?:§\s*)?3?\W*\s*(?:key\s+)?inventive\s+features?\b.*$",
    re.IGNORECASE | re.MULTILINE,
)
_ANY_HEADING_RE = re.compile(r"^#{1,6}\s+\S.*$", re.MULTILINE)

# "3.1 **Label.** body", "3.1 Label — body", "- 3.1 **Label.** body"
_ENTRY_RE = re.compile(
    r"^\s*[-*]?\s*(?P<ident>\d+\.\d+)(?P<end>[.)])?\s+(?P<rest>\S.*)$",
)
_BOLD_LABEL_RE = re.compile(r"^\*\*(?P<label>[^*]+?)\*\*\.?\s*(?P<body>.*)$")

# A list item of the feature section: "- Label: body", "* **Label.** body",
# "1. Label — body", at any indentation.
_BULLET_RE = re.compile(
    r"^(?P<indent>[ \t]*)"
    r"(?P<marker>[-*+]|\d{1,9}[.)])"
    r"(?P<gap>[ \t]+)"
    r"(?P<rest>\S.*)$"
)
_LABEL_COLON_RE = re.compile(r":(?=\s|$)")
_SENTENCE_END_RE = re.compile(r"\. ")
_NUMBERED_LABEL_END_RE = re.compile(r"\. |(?<=\s)—(?=\s)")
_BULLET_LABEL_END_RE = re.compile(
    rf"{_NUMBERED_LABEL_END_RE.pattern}|{_LABEL_COLON_RE.pattern}"
)
# Common unit symbols in decimal-leading labels ("3.3 V", "3.5 GHz").
# The micro prefix may be a micro sign (U+00B5) or a Greek mu (U+03BC).
_UNIT_RE = re.compile(
    r"(?:(?:[kKMGTmunp\u00b5\u03bc]?(?:Hz|Pa|V(?:AC|DC)?|A|W|F|H|N|J|K|C|S|T|"
    r"\u03a9|B|bps|m))"
    r"|Torr|Ohms?)(?![\w-])"
)
# Units whose capitalisation could make a measurement look like an ID.
# Beyond the symbols above this includes a qualified symbol ("Vdc",
# "Vrms"), the remaining SI symbols and their products ("Wh", "Nm",
# "MeV"), binary and bit sizes ("GiB", "Mbit"), units abbreviated in
# capitals ("RPM", "PSI"), a unit's own name ("Volt", "Kilohertz"), and
# any of these joined to a modifier ("MHz-wide"). A token that is also an
# ordinary label word or acronym ("Second", "Kelvin", "Amp", "HP", "LSB")
# is left out: it reads as a label, as it does anywhere else.
_CAPITAL_UNIT_RE = re.compile(
    r"(?:[kKMGTmunp\u00b5\u03bc]?(?:Hz|Pa|V(?:AC|DC|RMS|rms|dc|ac|pk|pp)?|"
    r"[AW](?:rms|dc|ac|pk)?|F|H|N|J|K|C|S|T|\u03a9|B|bps|m|"
    r"Wh|Ah|VA|Wb|Bq|Gy|Sv|eV|Da|Nm|rad|bit|b|iB)"
    r"|L|Torr|Gauss|Celsius|Fahrenheit"
    r"|(?:Kilo?|Mega?|Giga|Tera|Milli|Micro|Nano|Pico)"
    r"(?:volt|watt|hertz|ohm|farad|amp(?:ere)?|pascal|joule|newton|"
    # Length-wave compounds such as "Millimeter-wave" name a waveband.
    r"tesla|henry|coulomb|met(?:er|re)(?!-wave\b)|second|gram|lit(?:er|re)|torr)s?"
    r"|(?:Volt|Watt|Ohm|Farad|Ampere|Pascal|Decibel)s?|Hertz"
    r"|RPM|PSI[AG]?|KSI|BTU|MPH|KPH|FP[SM]|GP[MH]|S?CFM|SCCM|PP[MB]|"
    r"[KMG]SPS)"
    r"(?P<modifier>(?:-[a-z]+)+)?(?![\w-])"
)
# Lower-case symbols the patterns above leave out ("ms", "dB", "psi", "cm",
# "mL", "h", "°C", "%"), and the qualifiers that can follow a unit as a
# word of their own ("V DC").
_LOWER_UNIT_RE = re.compile(
    r"(?:[kmunpcd\u00b5\u03bc]?(?:s|g|[lL]|m|bar|mol|rad|dB[mcuVW]?|eV)"
    r"|psi[ag]?|rpm|pp[mb]|deg(?:rees?)?|mils?|in|inch(?:es)?|ft|lbs?|oz"
    r"|h(?:rs?)?|min|sec|rev|\u00b0[CF]?|%|percent)"
)
_UNIT_QUALIFIER_RE = re.compile(r"(?:DC|AC|RMS|dc|ac|rms|pk|pp|peak)")
# Units spelled out in lower case that _CAPITAL_UNIT_RE does not have,
# alone or joined ("newton-meters"). A quantity after a decimal is plural,
# so a singular that also names a part ("meter", "amp", "foot", "bit",
# "turn") is a unit only as the first half of such a pair.
_UNIT_NAMES = (
    r"(?:(?:arc)?(?:second|minute)|hour|day|week|month|year|metre|micron|"
    r"angstrom|yard|mile|gram|tonne|ton|pound|ounce|lit(?:er|re)|gallon|"
    r"joule|newton|coulomb|tesla|weber|kelvin|mole|candela|lumen|calorie|"
    r"radian|steradian|byte|knot)s?"
    r"|meters|feet|amps|bits|turns|cycles|counts|samples|revolutions|"
    r"rotations|henr(?:y|ies)|siemens|lux|baud"
)
_UNIT_NAME_RE = re.compile(
    rf"(?:(?:{_UNIT_NAMES}|meter|foot|amp|volt|watt|inch)-)*(?:{_UNIT_NAMES})"
)
# Words that join spelled-out units ("meters per second", "square feet").
_UNIT_PHRASE_WORDS = frozenset({"per", "square", "cubic", "squared", "cubed"})
# One unit can be built from others: a quotient or a product ("m/s",
# "N·m", "W/(m·K)"), with a power or a root on any factor ("m/s²", "m^2",
# "nV/√Hz").
_UNIT_JOIN_RE = re.compile(r"[/\u00b7\u22c5]")
_UNIT_AFFIX_RE = re.compile(
    r"^(?:\u221a|rt(?=[A-Z]))|(?:\^-?\d|\u207b?[\u00b9\u00b2\u00b3])$"
)
# For ambiguous initials such as S/H (also siemens per henry), a
# component noun supplies positive evidence independently of its description.
_SLASH_COMPONENT_RE = re.compile(
    r"[A-Z]/[A-Z]\s+(?i:converter|amplifier|buffer|latch|circuit|stage)\b"
)
# The first word of a name that cannot take a capital: a digit ("10-bit",
# "3D"), a Greek letter ("\u03c0-network"), or a capital further in ("eFuse",
# "nMOS", "pH").
_UNCAPITALISED_NAME_RE = re.compile(r"\d|[\u00b5\u03b1-\u03c9]|[a-z]+[A-Z]")
# What follows a unit when the text describes the quantity ("RPM is the
# minimum", "RPM at full load", "RPM measured under load") ...
_QUANTITY_WORD_RE = re.compile(
    r"(?:is|are|was|were|be|has|have|had|does|do|can|could|may|might|must|"
    r"shall|should|will|would|cannot|and|or|but|nor|than|then|if|when|while|"
    r"until|unless|as|so|that|which|not|only|just|more|less|a|an|the|this|"
    r"these|its|each|per|of|at|in|on|to|by|for|from|with|within|without|"
    r"under|over|above|below|across|after|before|between|during|near|"
    r"through|via|up|down|measured|required|needed|reached|used|rated|"
    r"recorded|observed|specified|allowed|applied|held|set)"
)
# ... and the head noun when it names one ("RPM minimum speed holds ...").
_QUANTITY_NOUN_RE = re.compile(
    r"(?:speed|velocity|acceleration|rate|frequency|pressure|vacuum|voltage|"
    r"current|power|energy|torque|force|load|flow|level|limit|threshold|"
    r"set-?point|minimum|maximum|min|max|peak|average|mean|nominal|typical|"
    r"range|span|bandwidth|tolerance|accuracy|precision|resolution|error|"
    r"margin|ripple|noise|drift|offset|drop|rise|loss|gain|step|increment|"
    r"ceiling|floor|target|value|reading|rating|requirement|specification|"
    r"capacity|temperature|width|clearance|delay|interval|duration|"
    r"operation|idle|supply|rail|unit)s?"
)
# A third-person verb ("limits", "exceeds", "powers"), as against a plural
# part ("sensors") or a singular in -s ("bus", "chassis").
_VERB_RE = re.compile(
    r"(?:pow|cov|low|trigg|deliv|off|ent|alt)ers|monitors"
    r"|[a-z]+(?<!er)(?<!or)(?<![suia])s"
)
_ADVERB_RE = re.compile(r"[a-z]{3,}(?<![bp])ly")
_MAX_LABEL_LEN = 90


def _frontmatter_title(text: str) -> Optional[str]:
    m = _FRONTMATTER_RE.match(text)
    if not m:
        return None
    t = _TITLE_RE.search(m.group(1))
    if not t:
        return None
    return t.group(1).strip().strip("\"'") or None


def _strip_frontmatter(text: str) -> str:
    m = _FRONTMATTER_RE.match(text)
    return text[m.end():] if m else text


# ---------------------------------------------------------------------------
# Tokenization / term ranking
# ---------------------------------------------------------------------------

_MARKUP_RE = re.compile(r"[*_`\[\]()<>{}]")
_TOKEN_RE = re.compile(r"[a-z][a-z0-9]*(?:-[a-z0-9]+)*")


def tokenize(text: str) -> List[str]:
    """Lowercase ``text`` into content tokens, in document order.

    Hyphenated compounds are preserved whole (``"split-path"``); markdown
    markup, units, and bare numbers are dropped. Stopwords and weak /
    too-short tokens are filtered. Duplicates are preserved so callers can
    rank by frequency.
    """

    cleaned = _MARKUP_RE.sub(" ", text.lower())
    out: List[str] = []
    for tok in _TOKEN_RE.findall(cleaned):
        tok = tok.strip("-")
        if len(tok) < _MIN_TERM_LEN:
            continue
        if tok in _STOPWORDS or tok in _WEAK_TERMS:
            continue
        out.append(tok)
    return out


def rank_terms(
    label: str, body: str, max_terms: int = _DEFAULT_MAX_TERMS
) -> List[str]:
    """Rank a feature's query vocabulary deterministically.

    Label tokens come first, in the order the label states them — the
    bolded heading is the operator's own summary of the feature and is the
    strongest available signal. Body tokens follow, ranked by descending
    frequency then alphabetically (a total order, so two runs over the same
    brief produce byte-identical queries). The result is deduplicated and
    truncated to ``max_terms``.
    """

    ordered: List[str] = []
    seen = set()
    for tok in tokenize(label):
        if tok not in seen:
            seen.add(tok)
            ordered.append(tok)

    counts = Counter(tok for tok in tokenize(body) if tok not in seen)
    for tok, _n in sorted(counts.items(), key=lambda kv: (-kv[1], kv[0])):
        ordered.append(tok)

    return ordered[:max_terms] if max_terms > 0 else ordered


# ---------------------------------------------------------------------------
# Entry parsing
# ---------------------------------------------------------------------------


def _split_text(
    rest: str, separator: re.Pattern, *, after_number: bool = False
) -> tuple:
    """Read a bold label or the short text before the first label separator."""
    bold = _BOLD_LABEL_RE.match(rest)
    if bold:
        label = bold.group("label").strip().rstrip(".")
        return label, bold.group("body").strip()

    end = separator.search(rest)
    if end and end.start() <= _MAX_LABEL_LEN:
        label = rest[:end.start()].strip()
        if end[0] == "—" or (after_number and end[0] == ":"):
            # "RPM is the minimum speed — measured under load" and
            # "VDC: measured at the sensor" both describe a quantity.
            subject = re.split(r"\s+(?:is|are|was|were)\b", label, maxsplit=1)[0]
            if _unit_phrase(subject):
                return "", rest
        return label, rest[end.end():].strip()
    return "", rest


def _read_entries(
    lines: List[str],
    starts: dict[int, tuple[re.Match, int]],
    *,
    numbered: bool,
    separator: re.Pattern = _SENTENCE_END_RE,
) -> List[tuple]:
    """Append the lines after each opening up to the next selected start."""
    entries = []
    boundaries = [*sorted(starts), len(lines)]
    for ordinal, (start, stop) in enumerate(pairwise(boundaries), 1):
        match, after_opening = starts[start]
        ident = match["ident"] if numbered else f"3.{ordinal}"
        label, body = _split_text(match["rest"].strip(), separator)
        text = "\n".join([body, *lines[after_opening:stop]]).strip()
        entries.append((ident, label, text))
    return entries


def _numbered_starts(lines: List[str]) -> dict[int, tuple[re.Match, int]]:
    return {
        index: (match, index + 1)
        for index, line in enumerate(lines)
        if (match := _ENTRY_RE.match(line))
    }


def _opening_paragraph(
    lines: List[str], start: int, stop: int
) -> tuple[str, int]:
    """Fold soft line breaks up to a block boundary or the next entry."""
    parts = [lines[start].rstrip()]
    index = start + 1
    while index < stop:
        line = lines[index].strip()
        if not line or _BULLET_RE.match(line) or line.startswith(
            (">", "```", "~~~")
        ):
            break
        parts.append(line)
        index += 1
    return " ".join(parts), index


def _numbered_sentence_label(
    rest: str, separator: re.Pattern = _SENTENCE_END_RE
) -> bool:
    """Check for a plain label and a description at the given boundary."""
    if rest.startswith("**"):
        return False
    label, _ = _split_text(rest, separator, after_number=True)
    return bool(label and not _LABEL_COLON_RE.search(label))


def _label_led(text: str) -> bool:
    """Recognise a bold phrase or a capitalised name after a decimal."""
    bold = _BOLD_LABEL_RE.match(text)
    if bold:
        # The author marked the whole name, even in "**pH compensation**"
        # or the single word "**eFuse**". Bolding just a unit ("**mm**
        # clearance", "**V DC** powers", "**m/s** limits") supplies no
        # such evidence.
        return not _unit_phrase(bold["label"])
    text = text.lstrip("*")
    return (
        text[:1].isupper()
        and not _plain_unit_match(_UNIT_RE, text)
        and not _capital_unit_led(text)
    )


def _unit_phrase(text: str) -> bool:
    """Every word is a unit or, after the first, a unit's qualifier."""
    text = re.sub(r"\bparts per (?:m|b|tr)illion\b", "ppm", text)
    words = [
        word for word in text.strip().rstrip(".:").split()
        if word not in _UNIT_PHRASE_WORDS
    ]
    return bool(words) and all(
        _unit_word(word) or (index and _UNIT_QUALIFIER_RE.fullmatch(word))
        for index, word in enumerate(words)
    )


def _unit_word(word: str) -> bool:
    """A unit symbol, or several joined into one ("m/s", "N·m").

    Every factor has to be a unit, so "I/O" and "A/D" stay names. A span
    that also reads as initials ("S/H") is a unit here, as "pH" is.
    """
    factors = _UNIT_JOIN_RE.split(word.replace("(", "").replace(")", ""))
    return all(
        _unit_symbol(_UNIT_AFFIX_RE.sub("", factor)) for factor in factors
    )


def _unit_symbol(word: str) -> bool:
    spellings = [word]
    if len(word) > 2 and word.islower():
        # A unit's name or capital abbreviation in lower case ("volts",
        # "mph").
        spellings += [word.capitalize(), word.upper()]
    for spelling in spellings:
        unit = _CAPITAL_UNIT_RE.fullmatch(spelling)
        if unit:
            # "T-slot" names a shape, as in _capital_unit_led.
            return not unit["modifier"] or unit.start("modifier") > 1
    return any(
        pattern.fullmatch(word)
        for pattern in (_UNIT_RE, _LOWER_UNIT_RE, _UNIT_NAME_RE)
    )


def _unit_opening(rest: str) -> bool:
    """A unit, plain or bold, follows the decimal ("RPM", "**V DC**")."""
    bold = _BOLD_LABEL_RE.match(rest)
    if bold:
        return _unit_phrase(bold["label"])
    return not rest.startswith(("**", "A ")) and _capital_unit_led(rest)


def _plain_unit_match(pattern: re.Pattern, text: str) -> Optional[re.Match]:
    """Check the whole slash expression before treating its prefix as a unit."""
    unit = pattern.match(text)
    if unit and text.startswith("/", unit.end()):
        word = text.split(maxsplit=1)[0]
        if not _unit_word(word.rstrip(".,:;")):
            return None
        # Both initials can be unit symbols. In "V/F converter" or "S/H
        # amplifier" the component noun supplies the rest of the name.
        if _SLASH_COMPONENT_RE.match(text):
            return None
    return unit


def _capital_unit_led(text: str) -> bool:
    """Recognise a unit or qualified unit, allowing shapes like "T-slot"."""
    unit = _plain_unit_match(_CAPITAL_UNIT_RE, text.lstrip("*"))
    return bool(unit) and (
        not unit["modifier"] or unit.start("modifier") > 1
    )


def _symbol_led(rest: str) -> bool:
    """A common unit symbol follows the decimal ("3.3 V", "3.5 GHz").

    "A" can also be an article ("A shield ring"), and "pH" is written
    before its number, so neither shows that the decimal is a quantity.
    """
    word = rest.split(maxsplit=1)[0]
    return word not in ("A", "pH") and bool(_plain_unit_match(_UNIT_RE, rest))


def _unit_led_name(rest: str) -> bool:
    """A unit opens the name of a part ("RPM governor regulates ...").

    Read the words from the unit to the sentence's verb. None at all ("RPM
    is the minimum", "RPM limits travel"), or a last one that names a
    quantity ("RPM minimum speed holds ..."), describes the measurement.
    So does a unit joined to a modifier ("MHz-wide" needs its number), and
    a common symbol: "3.3 V regulator" is a regulator for 3.3 V.
    """
    unit = _plain_unit_match(_CAPITAL_UNIT_RE, rest)
    if not unit or unit["modifier"] or _symbol_led(rest):
        return False
    head = ""
    for word in rest[unit.end():].split():
        plain = word.strip("*_`").rstrip(".,:;")
        if _QUANTITY_WORD_RE.fullmatch(plain) or _VERB_RE.fullmatch(plain):
            break
        if _ADVERB_RE.fullmatch(plain):
            continue
        head = plain
        if plain != word:
            break
    return head[:1].isalpha() and not _QUANTITY_NOUN_RE.fullmatch(head)


def _name_word(word: str) -> bool:
    """A capitalised word, or one that cannot be ("10-bit", "eFuse", "pH").

    A digit, a Greek letter or a capital after the first letter is part of
    the spelling, so the word opens a name as a capitalised one does; a
    decimal followed by another number is not a measurement. A unit spelled
    that way ("mV", "kHz", "dB") does not. "pH" does: acidity is written
    "pH 7", so after a decimal it is not that quantity's unit.
    """
    if word[:1].isupper():
        return True
    word = word.rstrip(".,:;")
    return bool(_UNCAPITALISED_NAME_RE.match(word)) and (
        word.split("-")[0] == "pH" or not _unit_word(word)
    )


def _continues_line(lines: List[str], start: int) -> bool:
    """The line above runs on into this one ("limited by a\\n3.4 RPM ...")."""
    above = lines[start - 1].rstrip() if start else ""
    return bool(above) and not above.endswith((".", "!", "?"))


def _explicit_intake_number(
    entry: re.Match,
    *,
    mixed: bool,
    numbered_inventory: bool = False,
    described: bool = False,
    wrapped: bool = False,
) -> bool:
    """Distinguish a section ID from a decimal in an intake label.

    ``described`` says the item goes on below its opening paragraph, and
    ``wrapped`` that its line may continue the sentence above.
    """
    if not entry["ident"].startswith("3."):
        return False
    if entry["end"]:
        return True
    rest = entry["rest"]
    bold = _BOLD_LABEL_RE.match(rest)
    if not bold:
        # An established inventory can use unit-shaped labels such as
        # "pH compensation". Require a complete label before taking that ID.
        word = rest.split(maxsplit=1)[0]
        if numbered_inventory:
            # A name may end at a colon just as it may at a dash, whether
            # it is capitalised or cannot be ("pH compensation: ...",
            # "10-bit ADC: ..."). Other lower-case text before a colon is
            # how a measurement note reads ("mm clearance: ...", "mV
            # offset: ..."), so it stays in the item above.
            separator = (
                _BULLET_LABEL_END_RE if _name_word(word) else _NUMBERED_LABEL_END_RE
            )
            if _numbered_sentence_label(rest, separator):
                return True
        if _symbol_led(rest):
            return False
        if word != "A" and _capital_unit_led(rest):
            # "RPM governor: ..." can name a feature in a numbered list,
            # and so can "RPM governor." over its description or "RPM
            # governor regulates ...". A sentence about the quantity ("RPM
            # is the minimum speed.") is a note.
            return numbered_inventory and (
                described
                or _numbered_sentence_label(rest, _BULLET_LABEL_END_RE)
                or (not wrapped and _unit_led_name(rest))
            )
        if not _name_word(word):
            return False
        if word[0].isalpha() and word.isupper():
            return numbered_inventory and not mixed
        return numbered_inventory or not mixed
    # A bold fragment may be part of a longer colon-delimited label,
    # e.g. "3.7 **mm** clearance: ...". A complete bold label still
    # provides evidence of an explicit ID.
    if (
        bold["label"].endswith((".", ":"))
        or rest[bold.end("label") + 2 :].startswith(".")
    ):
        return True
    body = bold["body"]
    # In a mixed list, bold text followed by lowercase prose could be an
    # inline unit ("3.7 **mm** clearance limits travel."). Reserve that
    # ambiguous spelling for lists numbered throughout. A bolded unit is a
    # measurement in any list; _unit_phrase is the one reading of a bold
    # span, so a shape name ("**T-slot**", "**H-bridge**") is not a unit.
    if body[:1].islower() and (mixed or _unit_phrase(bold["label"])):
        return False
    colon = _LABEL_COLON_RE.search(body)
    sentence_end = body.find(". ")
    return (
        colon is None
        or colon.start() == 0
        or 0 <= sentence_end < colon.start()
    )


def _parse_feature_section(body: str, heading: re.Match) -> List[tuple]:
    """Read the section's numbered entries, or its top-level bullets.

    The same grammar serves every spelling of the heading: an explicit
    ``N.M`` is an ID, and a decimal that only opens an item's text is
    left inside it.
    """
    next_heading = _ANY_HEADING_RE.search(body, heading.end())
    stop = next_heading.start() if next_heading else len(body)
    lines = body[heading.end() : stop].splitlines()

    # Locate top-level item boundaries before folding any bullet's text.
    # An apparent bare ID can be a wrapped measurement. Look at its own
    # paragraph, including a wrapped bold label, to decide whether it
    # starts a feature or stays in the preceding bullet.
    candidates = [
        index for index, line in enumerate(lines)
        if _BULLET_RE.match(line) or _ENTRY_RE.match(line)
    ]
    numbered = {}
    bullet_starts = set()
    marked_bullet = False
    plain_numbered_heading = False
    plain_numbered_ids = set()
    plain_label_without_unit = False
    label_led_ids = set()
    labelled_unnumbered_bullet = False
    ambiguous_bare = {}
    content_indent = None
    for start, stop in pairwise([*candidates, len(lines)]):
        line = lines[start].expandtabs(4)
        indent = len(line) - len(line.lstrip(" "))
        if content_indent is not None and indent >= content_indent:
            continue

        bullet = _BULLET_RE.match(line)
        if bullet:
            content_indent = bullet.start("rest")
            bullet_starts.add(start)
            # Keep numbering evidence from both sides of a bare opening
            # before deciding whether that line belongs to its parent.
            paragraph, _ = _opening_paragraph(lines, start, stop)
            rest = _BULLET_RE.match(paragraph)["rest"]
            entry = _ENTRY_RE.match(rest)
            if entry and entry["ident"].startswith("3."):
                if _explicit_intake_number(entry, mixed=True):
                    marked_bullet = True
                    continue
                if (
                    _label_led(entry["rest"])
                    and _explicit_intake_number(
                        entry, mixed=False, numbered_inventory=True
                    )
                ):
                    label_led_ids.add(entry["ident"])
                if _numbered_sentence_label(entry["rest"]):
                    plain_numbered_ids.add(entry["ident"])
                    plain_numbered_heading |= _explicit_intake_number(
                        entry, mixed=False
                    )
                    plain_label_without_unit |= not _plain_unit_match(
                        _UNIT_RE, entry["rest"]
                    )
            elif _split_text(rest, _BULLET_LABEL_END_RE)[0]:
                labelled_unnumbered_bullet = True
            continue

        entry = _ENTRY_RE.match(lines[start])
        after_opening = start + 1
        if bullet_starts and not numbered:
            paragraph, after_opening = _opening_paragraph(lines, start, stop)
            entry = _ENTRY_RE.match(paragraph)
            continues_bullet = bool(lines[start - 1].strip())
            # A period can end the preceding sentence ("gain at\n3.3.").
            # Give a bare decimal in a soft wrap independent numbering
            # evidence before using it to split the bullet.
            period_in_paragraph = continues_bullet and entry["end"] == "."
            if period_in_paragraph or not _explicit_intake_number(
                entry, mixed=continues_bullet
            ):
                if _explicit_intake_number(
                    entry,
                    mixed=continues_bullet,
                    numbered_inventory=True,
                    wrapped=_continues_line(lines, start),
                ):
                    ambiguous_bare[start] = (entry, after_opening)
                continue
        numbered[start] = (entry, after_opening)
        content_indent = None

    # Two distinct label-led IDs corroborate each other, so the list's
    # other bullets are notes on them, labelled or not. A decimal followed
    # by a unit, in any spelling, establishes nothing: that bullet keeps
    # its measurement and its neighbours stay features. A list numbered
    # throughout needs only distinct IDs and one label outside the unit
    # symbols.
    consistently_numbered = (
        len(plain_numbered_ids) > 1
        and len(plain_numbered_ids) == len(bullet_starts)
        and plain_label_without_unit
    )
    numbered_inventory = (
        bool(numbered) or marked_bullet or consistently_numbered
        or len(label_led_ids) > 1
        or (plain_numbered_heading and not labelled_unnumbered_bullet)
    )
    if numbered_inventory:
        numbered.update(ambiguous_bare)

    bullets = {}
    bullet_numbers = {}
    # Bullets whose own lines go on below the opening paragraph: nested
    # bullets, or a further paragraph.
    described = set()
    boundaries = sorted([*numbered, *bullet_starts, len(lines)])
    for start, stop in pairwise(boundaries):
        if start in bullet_starts:
            paragraph, end = _opening_paragraph(lines, start, stop)
            bullet = _BULLET_RE.match(paragraph)
            bullets[start] = (bullet, end)
            if any(line.strip() for line in lines[end:stop]):
                described.add(start)
            entry = _ENTRY_RE.match(bullet["rest"])
            if entry and _explicit_intake_number(
                entry,
                mixed=False,
                numbered_inventory=numbered_inventory,
                described=start in described,
            ):
                bullet_numbers[start] = (entry, end)

    # Among unnumbered bullets, an established inventory keeps the ID of
    # every label-led bullet, however its label is punctuated: a bold
    # label run into its sentence, a colon label, an acronym.
    mixed = len(bullet_numbers) < len(bullets)
    for start, (entry, end) in bullet_numbers.items():
        if (
            not mixed
            or (numbered_inventory and _label_led(entry["rest"]))
            or _explicit_intake_number(
                entry,
                mixed=True,
                numbered_inventory=numbered_inventory,
                described=start in described,
            )
        ):
            numbered[start] = (entry, end)

    # A quantity can have a second sentence, just like a numbered heading.
    # Where its decimal repeats a named feature's ID, keep the quantity in
    # the body, whether or not its unit is bold. Resolve both bare and
    # bullet-marked entries before slicing.
    unit_openings = {
        start: entry for start, (entry, _) in numbered.items()
        if not entry["end"] and _unit_opening(entry["rest"])
    }
    if unit_openings:
        named_ids = {
            entry["ident"] for start, (entry, _) in numbered.items()
            if start not in unit_openings
        }
        # A bullet-marked entry is in both maps. List its line once, so
        # its opening runs to the next item instead of stopping at itself.
        # A bare entry owns the bullets below it, up to the next entry.
        entry_starts = sorted([*numbered, len(lines)])
        boundaries = sorted({*numbered, *bullet_starts, len(lines)})
        for start, entry in unit_openings.items():
            # A label can end its line and leave the description to the
            # next one ("3.4 RPM governor.\nLimits speed under load."), so
            # look for it in the folded opening paragraph, and for the
            # description in the rest of the item.
            stop = boundaries[boundaries.index(start) + 1]
            paragraph, end = _opening_paragraph(lines, start, stop)
            opening = _ENTRY_RE.match(paragraph) or entry
            wrapped = False
            if start not in bullet_starts:
                stop = entry_starts[entry_starts.index(start) + 1]
                wrapped = _continues_line(lines, start)
            if entry["ident"] in named_ids or not (
                _split_text(
                    opening["rest"], _BULLET_LABEL_END_RE, after_number=True
                )[0]
                or any(line.strip() for line in lines[end:stop])
                or (not wrapped and _unit_led_name(opening["rest"]))
            ):
                del numbered[start]
            else:
                # A second quantity with this decimal is a note as well.
                named_ids.add(entry["ident"])

    if numbered:
        return _read_entries(
            lines, numbered, numbered=True, separator=_NUMBERED_LABEL_END_RE
        )
    return _read_entries(
        lines, bullets, numbered=False, separator=_BULLET_LABEL_END_RE
    )


def parse_features(
    brief_text: str, max_terms: int = _DEFAULT_MAX_TERMS
) -> List[Feature]:
    """Parse ``brief_text`` into a ranked list of :class:`Feature`.

    Resolution order (each step is used only when the previous yields
    nothing):

    1. The feature section: its numbered ``N.M`` entries or, when none is
       an explicit ID, its top-level bullets (numbered ``3.1``/``3.2``/...).
    2. Numbered entries anywhere in the document — only for a brief with
       no feature section, one that renamed or dropped the heading.
    3. A single synthetic ``title`` feature from the frontmatter ``title``.

    Raises:
        BriefFeatureError: when none of the three yields a feature.
    """

    title = _frontmatter_title(brief_text)
    body = _strip_frontmatter(brief_text)

    heading = _FEATURE_HEADING_RE.search(body)
    if heading:
        entries = _parse_feature_section(body, heading)
    else:
        lines = body.splitlines()
        starts = _numbered_starts(lines)
        entries = _read_entries(lines, starts, numbered=True)

    features: List[Feature] = []
    for ident, label, text in entries:
        terms = rank_terms(label, text, max_terms=max_terms)
        if not terms:
            continue
        features.append(
            Feature(ident=ident, label=label, text=text, terms=terms)
        )

    if features:
        return features

    if title:
        terms = rank_terms(title, "", max_terms=max_terms)
        if terms:
            return [
                Feature(
                    ident="title",
                    label=title,
                    text=title,
                    terms=terms,
                )
            ]

    raise BriefFeatureError(
        "no inventive features could be parsed from the brief "
        "(looked for a '§3 — Inventive features' or 'Key inventive features' "
        "section of 'N.M ...' numbered entries or top-level bullets — without "
        "one, such numbered entries anywhere in the document — then the "
        "frontmatter title). "
        "Pass --query \"<terms>\" to search explicitly."
    )


def load_features(
    brief_path: Path, max_terms: int = _DEFAULT_MAX_TERMS
) -> List[Feature]:
    """Read ``brief_path`` and parse it via :func:`parse_features`."""

    brief_path = Path(brief_path)
    if not brief_path.is_file():
        raise BriefFeatureError(
            f"no BRIEF.md at {brief_path} — ip-search derives its queries "
            f"from the thread's inventive-feature inventory. Either add a "
            f"BRIEF.md or pass --query \"<terms>\"."
        )
    return parse_features(
        brief_path.read_text(encoding="utf-8"), max_terms=max_terms
    )


def features_from_query(
    query: str, max_terms: int = _DEFAULT_MAX_TERMS
) -> List[Feature]:
    """Build the single synthetic feature for an operator ``--query``."""

    terms = rank_terms(query, "", max_terms=max_terms)
    if not terms:
        raise BriefFeatureError(
            f"--query {query!r} yielded no searchable terms after "
            f"stopword filtering."
        )
    return [Feature(ident="q1", label=query.strip(), text=query, terms=terms)]


def merge_terms(features: Sequence[Feature], max_terms: int = 0) -> List[str]:
    """Union of every feature's terms, in first-appearance order."""

    out: List[str] = []
    seen = set()
    for feat in features:
        for tok in feat.terms:
            if tok not in seen:
                seen.add(tok)
                out.append(tok)
    return out[:max_terms] if max_terms > 0 else out


__all__ = [
    "BriefFeatureError",
    "Feature",
    "features_from_query",
    "load_features",
    "merge_terms",
    "parse_features",
    "rank_terms",
    "tokenize",
]
