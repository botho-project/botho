"""Brief → inventive-feature parsing and query construction (issue #957).

Covers the three-tier resolution order (canonical ``§3`` section →
whole-document numbered-entry scan → frontmatter title), the deterministic
term ranking that makes two runs over one brief build identical queries,
and the ``--query`` bypass.
"""

from __future__ import annotations

import pytest

from _ip_search_fixtures import BRIEF_TEXT, INTAKE_BRIEF_TEXT, make_thread
from _ip_search_skill_lib import brief_features, query


# ---------------------------------------------------------------------------
# Section parsing
# ---------------------------------------------------------------------------


def test_parses_numbered_features_from_section_3():
    feats = brief_features.parse_features(BRIEF_TEXT)
    assert [f.ident for f in feats] == ["3.1", "3.2"]
    assert feats[0].label == "Split-path excitation network"
    assert feats[1].label == "Self-referencing offset-cancellation node"


def test_section_4_entries_are_not_treated_as_features():
    """§4 embodiments live under a later heading and must not leak in."""

    feats = brief_features.parse_features(BRIEF_TEXT)
    assert "4.1" not in [f.ident for f in feats]


def test_label_tokens_lead_the_ranked_terms():
    feats = brief_features.parse_features(BRIEF_TEXT)
    terms = feats[0].terms
    assert terms[:3] == ["split-path", "excitation", "network"]


def test_term_ranking_is_deterministic():
    a = brief_features.parse_features(BRIEF_TEXT)
    b = brief_features.parse_features(BRIEF_TEXT)
    assert [f.terms for f in a] == [f.terms for f in b]


def test_stopwords_and_patent_boilerplate_are_dropped():
    terms = brief_features.rank_terms(
        "A method and apparatus wherein the present invention",
        "said embodiment comprising a widget",
    )
    assert "method" not in terms
    assert "apparatus" not in terms
    assert "wherein" not in terms
    assert "widget" in terms


def test_max_terms_caps_the_vocabulary():
    feats = brief_features.parse_features(BRIEF_TEXT, max_terms=4)
    assert all(len(f.terms) <= 4 for f in feats)


# ---------------------------------------------------------------------------
# Non-provisional intake shape (``ip-uspto-intake`` bullet list)
# ---------------------------------------------------------------------------

_INTAKE_TITLE = (
    "Passive thermal compensation network for a piezoresistive pressure sensor"
)


def _intake_brief(
    features: str, heading: str = "## 3. Key inventive features"
) -> str:
    """The intake's feature section under ``heading`` over ``features``,
    followed by a ranges section whose bullet opens with a decimal."""

    return (
        "---\n"
        "thread: acme-widget\n"
        f"title: {_INTAKE_TITLE}\n"
        "---\n"
        "\n"
        f"{heading}\n"
        f"{features}"
        "\n"
        "## 5. Ranges and alternatives\n"
        "- 0.4 to 1.2 PTAT-to-constant-current ratio; preferred 0.7.\n"
    )


# Every spelling of the feature heading the parser recognises (#1722).
_HEADING_SPELLINGS = (
    "## 3. Key inventive features",
    "## Key inventive features",
    "### 3. Key inventive features",
    "## 3. Inventive features",
    "## Inventive features",
    "## 3. Inventive Features",
    "## §3 — Inventive features",
)


def test_intake_bullets_are_read_as_numbered_features():
    feats = brief_features.parse_features(INTAKE_BRIEF_TEXT)
    assert [f.ident for f in feats] == ["3.1", "3.2", "3.3"]
    assert [f.label for f in feats] == [
        "Split-path excitation network",
        "Self-referencing offset node",
        "Single trim-once span resistor",
    ]


def test_intake_range_bullet_in_a_later_section_is_not_a_feature():
    feats = brief_features.parse_features(INTAKE_BRIEF_TEXT)
    idents = [f.ident for f in feats]
    assert "title" not in idents
    assert all(ident.startswith("3.") for ident in idents)
    assert all("ptat-to-constant-current" not in f.terms for f in feats)


@pytest.mark.parametrize("measurement", ["0.5", "3.1"])
def test_measurement_in_intake_list_preserves_each_feature(measurement):
    feats = brief_features.parse_features(
        _intake_brief(
            "- Split-path excitation network: balances bridge drift.\n"
            f"- {measurement} mm isolation slot: decouples the sensor.\n"
            "  - 0.2 mm shim limits deflection.\n"
            "  0.8 mm clearance permits movement.\n"
            "- Self-referencing offset node: cancels offset drift.\n"
        )
    )
    assert [(f.ident, f.label) for f in feats] == [
        ("3.1", "Split-path excitation network"),
        ("3.2", f"{measurement} mm isolation slot"),
        ("3.3", "Self-referencing offset node"),
    ]
    assert "shim" in feats[1].terms and "clearance" in feats[1].terms
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.2", "3.3", "union"
    ]


@pytest.mark.parametrize(
    "measurement", ["3.7 mm", "0.5 **mm**", "3.7 **mm**"]
)
def test_single_decimal_leading_intake_bullet_keeps_its_measurement(
    measurement,
):
    feats = brief_features.parse_features(
        _intake_brief(f"- {measurement} isolation slot: decouples the sensor.\n")
    )
    assert [(f.ident, f.label) for f in feats] == [
        ("3.1", f"{measurement} isolation slot")
    ]


@pytest.mark.parametrize(
    "measurement", ["0.5 mm trench", "3.7 mm trench", "3.3 VDC barrier"]
)
def test_unindented_measurement_continues_its_intake_bullet(measurement):
    feats = brief_features.parse_features(
        _intake_brief(
            "- Isolation slot: the sensor is separated from its carrier by a\n"
            f"{measurement}. It reduces coupling.\n"
            "- Shield ring: a grounded electrode protects the bridge.\n"
            "- Offset node: a matched divider cancels drift.\n"
        )
    )
    assert [(f.ident, f.label) for f in feats] == [
        ("3.1", "Isolation slot"),
        ("3.2", "Shield ring"),
        ("3.3", "Offset node"),
    ]
    assert f"{measurement}" in feats[0].text
    assert measurement not in feats[1].text
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.2", "3.3", "union"
    ]


@pytest.mark.parametrize("wrap", ["\n", "\n  "])
def test_wrapped_decimal_at_end_of_sentence_preserves_intake_queries(wrap):
    def parse(separator):
        return brief_features.parse_features(
            _intake_brief(
                "- Split-path network: balances excitation.\n"
                f"- Gain limiter: caps the feedback gain at{separator}"
                "3.3. This prevents saturation.\n"
                "- Offset node: cancels drift.\n"
            )
        )

    unwrapped = parse(" ")
    wrapped = parse(wrap)
    assert [(f.ident, f.label, f.text) for f in wrapped] == [
        ("3.1", "Split-path network", "balances excitation."),
        (
            "3.2", "Gain limiter",
            "caps the feedback gain at 3.3. This prevents saturation.",
        ),
        ("3.3", "Offset node", "cancels drift."),
    ]
    queries = query.build_queries(wrapped)
    assert [q.ident for q in queries] == ["3.1", "3.2", "3.3", "union"]
    assert queries == query.build_queries(unwrapped)


@pytest.mark.parametrize("measurement", ["0.5", "3.7"])
def test_bold_unit_in_intake_bullet_preserves_each_feature(measurement):
    feats = brief_features.parse_features(
        _intake_brief(
            f"- {measurement} **mm** clearance: decouples the sensor.\n"
            "- Shield ring: a grounded electrode protects the bridge.\n"
            "- Offset node: a matched divider cancels drift.\n"
        )
    )
    assert [(f.ident, f.label) for f in feats] == [
        ("3.1", f"{measurement} **mm** clearance"),
        ("3.2", "Shield ring"),
        ("3.3", "Offset node"),
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.2", "3.3", "union"
    ]


def test_explicitly_numbered_bullets_keep_their_identifiers():
    feats = brief_features.parse_features(
        _intake_brief(
            "- 3.4 **Isolation slot.** Decouples the sensor.\n"
            "- 3.7) Shield ring. Protects the bridge.\n"
        )
    )
    assert [(f.ident, f.label) for f in feats] == [
        ("3.4", "Isolation slot"), ("3.7", "Shield ring")
    ]


def test_plain_numbered_bullets_in_provisional_section_keep_their_ids():
    feats = brief_features.parse_features(
        "## §3 — Inventive features\n"
        "- 3.4 Isolation slot. Decouples the sensor.\n"
        "- 3.7 Shield ring. Protects the bridge.\n"
    )
    assert [f.ident for f in feats] == ["3.4", "3.7"]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
def test_provisional_numbered_bullets_with_supporting_bullet_keep_ids(heading):
    feats = brief_features.parse_features(
        _intake_brief(
            "- 3.4 **Isolation slot.** Decouples the sensor.\n"
            "- Clearance is measured at room temperature.\n"
            "- 3.7 Shield ring. Protects the bridge.\n",
            heading,
        )
    )
    assert [(f.ident, f.label) for f in feats] == [
        ("3.4", "Isolation slot"), ("3.7", "Shield ring")
    ]
    assert "Clearance is measured" in feats[0].text
    assert "Protects the bridge" in feats[1].text
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.4", "3.7", "union"
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize(
    ("measurement", "note"),
    [
        ("3.3 RPM is the minimum stable speed.", "- Speed is measured under load."),
        ("3.5 RPM is the minimum stable speed.", ""),
        ("3.5 Vdc powers the motor.", ""),
        ("3.3 **RPM** is the minimum stable speed.", ""),
        ("3.3 RPM is the minimum stable speed. Measure under load.", ""),
        ("3.5 mm clearance: measured around the casing.", ""),
        # A unit before a colon is a quantity whatever its spelling, and
        # so is a bolded unit, including one letter of a shape's name.
        ("3.5 mV offset: measured at the output.", ""),
        ("3.5 pH: measured at the probe.", ""),
        ("3.5 **ms** delay limits the loop.", ""),
        ("3.5 **m/s** limits forward travel.", ""),
        ("3.5 **T** field saturates the core.", ""),
    ],
)
def test_measurement_in_a_numbered_inventory_stays_with_its_feature(
    heading, measurement, note
):
    controller_body = f"Regulates the motor.\n- {measurement}"
    if note:
        controller_body += f"\n{note}"
    feats = brief_features.parse_features(
        _intake_brief(
            f"- 3.3 **Spindle controller.** {controller_body}\n"
            "- 3.7 **Bearing mount.** Damps vibration.\n",
            heading,
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == ["3.3", "3.7", "union"]
    assert [(f.label, f.text) for f in feats] == [
        ("Spindle controller", controller_body),
        ("Bearing mount", "Damps vibration."),
    ]


def test_wrapped_measurement_can_repeat_a_later_bare_feature_id():
    feats = brief_features.parse_features(
        "## §3 — Inventive features\n"
        "3.3 **Spindle controller.** Regulates the motor.\n"
        "3.7 RPM is the minimum stable speed. Measure under load.\n"
        "3.7 **Bearing mount.** Damps vibration.\n"
    )
    assert [q.ident for q in query.build_queries(feats)] == ["3.3", "3.7", "union"]
    assert feats[0].text == (
        "Regulates the motor.\n3.7 RPM is the minimum stable speed. Measure under load."
    )


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
def test_bold_technical_names_keep_their_ids_across_a_labelled_note(heading):
    note = "- Measurement conditions: test at room temperature."
    feats = brief_features.parse_features(
        _intake_brief(
            "- 3.4 **eFuse trim** sets the operating point.\n"
            f"{note}\n"
            "- 3.7 **pH compensation** stabilizes the output.\n",
            heading,
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == ["3.4", "3.7", "union"]
    assert [(f.label, f.text) for f in feats] == [
        ("eFuse trim", f"sets the operating point.\n{note}"),
        ("pH compensation", "stabilizes the output."),
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize(
    ("first", "last"),
    [
        ("eFuse", "Shield ring"), ("Shield ring", "eFuse"), ("eFuse", "nMOS"),
        # A slash can join the parts of a name as well as of a unit.
        ("I/O", "Shield ring"), ("A/D", "I/O"),
        ("V/F converter", "S/H amplifier"),
    ],
)
def test_one_word_bold_name_keeps_its_id_across_a_labelled_note(
    heading, first, last
):
    note = "- Measurement conditions: test at room temperature."
    feats = brief_features.parse_features(
        _intake_brief(
            f"- 3.4 **{first}** protects the regulator.\n"
            f"{note}\n"
            f"- 3.7 **{last}** diverts leakage.\n",
            heading,
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == ["3.4", "3.7", "union"]
    assert [(f.label, f.text) for f in feats] == [
        (first, f"protects the regulator.\n{note}"),
        (last, "diverts leakage."),
    ]


# Units built from other units (a quotient, a product, a power, a root),
# and units spelled out or abbreviated in lower case.
_COMPOUND_UNITS = (
    "m/s", "km/h", "V/\u00b5s", "mV/\u00b0C", "kbit/s", "m/s\u00b2", "m/s^2",
    "N\u00b7m", "mm\u00b2", "V/V", "nV/\u221aHz", "W/(m\u00b7K)", "L/min", "V/\u03bcs",
)
_LOWER_CASE_UNITS = ("volts", "ohms", "mph", "cm", "\u00b0C", "%")
# Both Unicode spellings of the micro prefix occur in briefs.
_LENGTH_UNITS = ("\u00b5m", "\u03bcm", "inch", "inches")
# Names whose capitalised spelling is an ordinary label word, and phrases.
_SPELLED_OUT_UNITS = (
    "seconds", "minutes", "hours", "meters", "metres", "grams", "liters",
    "amps", "kelvin", "radians", "turns", "cycles", "feet", "pounds",
    "meters per second", "square millimeters", "degrees Celsius",
    "parts per million", "newton-meters", "amp-hours",
)


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize(
    "unit",
    [*_COMPOUND_UNITS, *_LOWER_CASE_UNITS, *_LENGTH_UNITS, *_SPELLED_OUT_UNITS],
)
def test_bold_units_leave_a_labelled_neighbour_a_feature(heading, unit):
    """Two bolded units are two measurements, not a numbered inventory."""

    feats = brief_features.parse_features(
        _intake_brief(
            f"- 3.3 **{unit}** limits forward travel.\n"
            "- Optical encoder: measures the angle.\n"
            f"- 3.5 **{unit}** limits return travel.\n",
            heading,
        )
    )
    assert [(f.ident, f.label, f.text) for f in feats] == [
        ("3.1", "", f"3.3 **{unit}** limits forward travel."),
        ("3.2", "Optical encoder", "measures the angle."),
        ("3.3", "", f"3.5 **{unit}** limits return travel."),
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.2", "3.3", "union"
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize(
    "unit", ["V DC", "V rms", "RPM", "mm", "ms", "m/s", "V/\u00b5s"]
)
@pytest.mark.parametrize("note", ["- Voltage is measured under load.", ""])
def test_bold_unit_repeating_a_feature_id_stays_with_that_feature(
    heading, unit, note
):
    """A bolded unit is a measurement: it never takes a second "3.3"."""

    controller_body = f"Regulates the motor.\n- 3.3 **{unit}** powers the motor."
    if note:
        controller_body += f"\n{note}"
    feats = brief_features.parse_features(
        _intake_brief(
            f"- 3.3 **Spindle controller.** {controller_body}\n"
            "- 3.7 **Bearing mount.** Damps vibration.\n",
            heading,
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == ["3.3", "3.7", "union"]
    assert [(f.label, f.text) for f in feats] == [
        ("Spindle controller", controller_body),
        ("Bearing mount", "Damps vibration."),
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize("marker", ["", "- "], ids=["bare", "bullet"])
@pytest.mark.parametrize(
    ("label", "body"),
    [
        ("", "A/D converter digitizes the feedback signal."),
        ("", "V/F converter sets the pulse rate."),
        ("", "S/H amplifier samples the input."),
        ("", "S/H stage samples the input."),
        ("", "S/H buffer samples the input."),
        ("", "S/H latch can store the sample."),
        ("", "VDC isolation switch: disconnects the sensor."),
        ("RPM governor", "limits speed under load."),
        ("VDC isolation switch", "disconnects the sensor."),
    ],
)
def test_plain_numbered_technical_feature_keeps_its_query(heading, marker, label, body):
    entry = f"{label} — {body}" if label else body
    feats = brief_features.parse_features(
        _intake_brief(
            f"{marker}3.1 Optical encoder. Measures spindle speed.\n\n"
            f"{marker}3.4 {entry}\n\n"
            f"{marker}3.7 Bearing mount. Damps vibration.\n",
            heading,
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == ["3.1", "3.4", "3.7", "union"]
    assert [(f.label, f.text) for f in feats] == [
        ("Optical encoder", "Measures spindle speed."),
        (label, body),
        ("Bearing mount", "Damps vibration."),
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize("marker", ["", "- "], ids=["bare", "bullet"])
@pytest.mark.parametrize(
    ("entry", "label", "body"),
    [
        # One unit letter and a hyphen name a shape, bold or not.
        ("**T-slot** retains the guide rail.", "T-slot", "retains the guide rail."),
        ("**H-bridge** drives the motor.", "H-bridge", "drives the motor."),
        ("**V-groove** aligns the fibre.", "V-groove", "aligns the fibre."),
        ("**C-clamp** holds the casing.", "C-clamp", "holds the casing."),
        ("T-slot retains the guide rail.", "", "T-slot retains the guide rail."),
        # A name that cannot take a capital may end at a colon.
        (
            "pH compensation: corrects sensor drift.",
            "", "pH compensation: corrects sensor drift.",
        ),
        (
            "eFuse trim: sets the operating point.",
            "", "eFuse trim: sets the operating point.",
        ),
        (
            "nMOS switch: disconnects the load.",
            "", "nMOS switch: disconnects the load.",
        ),
    ],
)
def test_numbered_shape_or_lower_case_name_keeps_its_query(
    heading, marker, entry, label, body
):
    """From the review of ``ec3279f8``: the entry is not the encoder's note."""

    feats = brief_features.parse_features(
        _intake_brief(
            f"{marker}3.1 Optical encoder. Measures spindle speed.\n"
            f"{marker}3.4 {entry}\n"
            f"{marker}3.7 Bearing mount. Damps vibration.\n",
            heading,
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == ["3.1", "3.4", "3.7", "union"]
    assert [(f.label, f.text) for f in feats] == [
        ("Optical encoder", "Measures spindle speed."),
        (label, body),
        ("Bearing mount", "Damps vibration."),
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize("marker", ["", "- "], ids=["bare", "bullet"])
@pytest.mark.parametrize("note", ["- Shield the cable under load.\n", ""])
@pytest.mark.parametrize(
    "entry",
    [
        # The description can be the name's own sentence, or absent.
        "RPM governor regulates the spindle.",
        "RPM speed governor automatically limits travel.",
        "RPM sensors monitor the spindle.",
        "RPM governor",
        "PSI regulator limits the pressure.",
        "PSI relief valve can vent the line.",
        "pH compensation corrects sensor drift.",
        "eFuse trim sets the operating point.",
        # A decimal followed by another number is not a measurement.
        "10-bit ADC: digitizes the sensor output.",
        "10-bit ADC digitizes the sensor output.",
        "3D stack: shortens the path.",
        "3D stack shortens the path.",
        "\u03c0-network: matches the antenna.",
    ],
)
def test_numbered_component_keeps_its_query_whatever_opens_its_name(
    heading, marker, note, entry
):
    """From the review of ``3b57dae1``: the entry is not the encoder's note."""

    feats = brief_features.parse_features(
        _intake_brief(
            f"{marker}3.1 Optical encoder. Measures spindle speed.\n{note}"
            f"{marker}3.4 {entry}\n"
            f"{marker}3.7 Bearing mount. Damps vibration.\n",
            heading,
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == ["3.1", "3.4", "3.7", "union"]
    assert [(f.label, f.text) for f in feats] == [
        ("Optical encoder", f"Measures spindle speed.\n{note}".strip()),
        ("", entry),
        ("Bearing mount", "Damps vibration."),
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize("marker", ["", "- "], ids=["bare", "bullet"])
@pytest.mark.parametrize(
    "measurement",
    [
        "3.3 RPM is the minimum stable speed.",
        "3.3 RPM limits forward travel.",
        "3.3 RPM at full load.",
        "3.3 RPM minimum speed holds the spindle.",
        "3.3 RPM governor setpoint limits travel.",
        "3.3 PSI line pressure seats the valve.",
        "3.3 Vdc powers the motor.",
        "3.3 V regulator powers the encoder.",
        "3.3 pH is the setpoint.",
    ],
)
def test_sentence_about_a_quantity_stays_in_the_encoder_body(
    heading, marker, measurement
):
    feats = brief_features.parse_features(
        _intake_brief(
            f"{marker}3.1 Optical encoder. Measures spindle speed.\n"
            f"{marker}{measurement}\n"
            f"{marker}3.7 Bearing mount. Damps vibration.\n",
            heading,
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == ["3.1", "3.7", "union"]
    assert feats[0].text == f"Measures spindle speed.\n{marker}{measurement}"


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize("marker", ["", "- "], ids=["bare", "bullet"])
def test_wrapped_line_opening_with_a_rated_part_stays_in_its_feature(
    heading, marker
):
    feats = brief_features.parse_features(
        _intake_brief(
            f"{marker}3.1 Optical encoder. Its speed is held by a\n"
            "3.4 RPM governor on the shaft.\n"
            f"{marker}3.7 Bearing mount. Damps vibration.\n",
            heading,
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == ["3.1", "3.7", "union"]
    assert feats[0].text.split() == (
        "Its speed is held by a 3.4 RPM governor on the shaft.".split()
    )


@pytest.mark.parametrize("measurement", [
    "3.5 V/V is the minimum gain.",
    "3.5 V/µs limits the slew rate.",
    "3.5 S/H is the measured ratio.",
    "3.5 S/H exceeds limits under load.",
    "3.5 VDC: measured at the sensor.",
    "3.5 VDC is the threshold: measured at the sensor.",
    "3.5 RPM — measured under load.",
    "3.5 RPM is the minimum speed — measured under load.",
])
def test_unit_in_a_bare_measurement_stays_in_the_encoder_body(measurement):
    feats = brief_features.parse_features(
        _intake_brief(
            "3.1 Optical encoder. Measures spindle speed.\n"
            f"{measurement}\n"
            "3.7 Bearing mount. Damps vibration.\n"
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == ["3.1", "3.7", "union"]
    assert feats[0].text == f"Measures spindle speed.\n{measurement}"


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize("wrap", ["\n", " "])
def test_unit_led_feature_name_keeps_its_id_when_its_description_wraps(
    heading, wrap
):
    feats = brief_features.parse_features(
        _intake_brief(
            "3.1 Spindle controller. Regulates the motor.\n"
            "\n"
            f"3.4 RPM governor.{wrap}Limits speed under load.\n"
            "\n"
            "3.7 Bearing mount. Damps vibration.\n",
            heading,
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.4", "3.7", "union"
    ]
    assert (feats[0].label, feats[0].text) == (
        "Spindle controller", "Regulates the motor."
    )
    assert "governor" in f"{feats[1].label} {feats[1].text}"
    assert "Limits speed under load." in feats[1].text
    assert (feats[2].label, feats[2].text) == ("Bearing mount", "Damps vibration.")


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize("marker", ["-", "*", "+"])
@pytest.mark.parametrize("wrap", ["\n  ", "\n", " "])
def test_bulleted_unit_led_feature_name_keeps_its_id_when_its_description_wraps(
    heading, marker, wrap
):
    """A bullet's label can end its line, like a bare entry's."""

    feats = brief_features.parse_features(
        _intake_brief(
            f"{marker} 3.1 Spindle controller. Regulates the motor.\n"
            f"{marker} 3.4 RPM governor.{wrap}Limits speed under load.\n"
            f"{marker} 3.7 Bearing mount. Damps vibration.\n",
            heading,
        )
    )
    assert [(f.ident, f.label, f.text) for f in feats] == [
        ("3.1", "Spindle controller", "Regulates the motor."),
        ("3.4", "RPM governor", "Limits speed under load."),
        ("3.7", "Bearing mount", "Damps vibration."),
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.4", "3.7", "union"
    ]


# A unit-led name over a description that is not in its own paragraph:
# (the features, the governor's text).
_GOVERNOR_OVER_ITS_DESCRIPTION = (
    (
        "- 3.1 Spindle controller. Regulates the motor.\n"
        "- 3.4 RPM governor.\n"
        "  - Limits speed under load.\n"
        "- 3.7 Bearing mount. Damps vibration.\n",
        "RPM governor.\n  - Limits speed under load.",
    ),
    (
        "- 3.1 Spindle controller. Regulates the motor.\n"
        "- 3.4 RPM governor.\n"
        "\n"
        "  Limits speed under load.\n"
        "- 3.7 Bearing mount. Damps vibration.\n",
        "RPM governor.\n\n  Limits speed under load.",
    ),
    (
        "3.1 Spindle controller. Regulates the motor.\n"
        "\n"
        "3.4 RPM governor.\n"
        "\n"
        "Limits speed under load.\n"
        "\n"
        "3.7 Bearing mount. Damps vibration.\n",
        "RPM governor.\n\nLimits speed under load.",
    ),
    (
        "3.1 Spindle controller. Regulates the motor.\n"
        "\n"
        "3.4 RPM governor.\n"
        "- Limits speed under load.\n"
        "\n"
        "3.7 Bearing mount. Damps vibration.\n",
        "RPM governor.\n- Limits speed under load.",
    ),
)


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize(("features", "governor"), _GOVERNOR_OVER_ITS_DESCRIPTION)
def test_unit_led_feature_name_keeps_its_id_over_a_description_below_it(
    heading, features, governor
):
    feats = brief_features.parse_features(_intake_brief(features, heading))
    assert [(f.ident, f.label, f.text) for f in feats] == [
        ("3.1", "Spindle controller", "Regulates the motor."),
        ("3.4", "", governor),
        ("3.7", "Bearing mount", "Damps vibration."),
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.4", "3.7", "union"
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
def test_measurement_with_a_nested_note_still_cannot_repeat_a_feature_id(heading):
    controller_body = (
        "Regulates the motor.\n"
        "- 3.3 RPM is the minimum stable speed.\n"
        "  - Measured under load."
    )
    feats = brief_features.parse_features(
        _intake_brief(
            f"- 3.3 **Spindle controller.** {controller_body}\n"
            "- 3.7 **Bearing mount.** Damps vibration.\n",
            heading,
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == ["3.3", "3.7", "union"]
    assert [(f.label, f.text) for f in feats] == [
        ("Spindle controller", controller_body),
        ("Bearing mount", "Damps vibration."),
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize(
    ("first_label", "last_label", "support"),
    [
        (
            "Isolation slot", "Shield ring",
            "Clearance is measured at room temperature. The gap is 1 mm.",
        ),
        ("ADC input", "DAC output", "Clearance is measured at room temperature."),
    ],
)
def test_plain_numbered_features_keep_ids_across_a_supporting_note(
    heading, first_label, last_label, support
):
    feats = brief_features.parse_features(
        _intake_brief(
            f"- 3.4 {first_label}. Decouples the sensor.\n"
            f"- {support}\n"
            f"- 3.7 {last_label}. Protects the bridge.\n",
            heading,
        )
    )
    assert [(f.ident, f.label, f.text) for f in feats] == [
        ("3.4", first_label, f"Decouples the sensor.\n- {support}"),
        ("3.7", last_label, "Protects the bridge."),
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.4", "3.7", "union"
    ]


# Notes that carry a label of their own, in each spelling a brief can use.
_LABELLED_NOTES = (
    "- Measurement conditions: clearance is measured at room temperature.",
    "- **Measurement conditions.** Clearance is measured at room temperature.",
    "- **Measurement conditions:** clearance is measured at room temperature.",
    "* Measurement conditions: clearance is measured. The gap is 1 mm.",
    "1. Measurement conditions: clearance is measured at room temperature.",
    "- 0.5 mm clearance: measured at room temperature.",
)


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize("note", _LABELLED_NOTES)
@pytest.mark.parametrize(
    ("first_label", "last_label"),
    [("Isolation slot", "Shield ring"), ("ADC input", "DAC output")],
)
def test_labelled_supporting_note_stays_in_its_numbered_feature(
    heading, note, first_label, last_label
):
    feats = brief_features.parse_features(
        _intake_brief(
            f"- 3.4 {first_label}. Decouples the sensor.\n"
            f"{note}\n"
            f"- 3.7 {last_label}. Protects the bridge.\n",
            heading,
        )
    )
    assert [(f.ident, f.label, f.text) for f in feats] == [
        ("3.4", first_label, f"Decouples the sensor.\n{note}"),
        ("3.7", last_label, "Protects the bridge."),
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.4", "3.7", "union"
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
def test_labelled_bullet_ahead_of_the_numbered_features_keeps_their_ids(
    heading,
):
    feats = brief_features.parse_features(
        _intake_brief(
            "- Scope: the features below are listed in priority order.\n"
            "- 3.4 Isolation slot. Decouples the sensor.\n"
            "- 3.7 Shield ring. Protects the bridge.\n",
            heading,
        )
    )
    assert [(f.ident, f.label, f.text) for f in feats] == [
        ("3.4", "Isolation slot", "Decouples the sensor."),
        ("3.7", "Shield ring", "Protects the bridge."),
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.4", "3.7", "union"
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
def test_labelled_bullet_between_measurement_labels_stays_a_feature(heading):
    """Unit-shaped labels do not turn a labelled neighbour into a note."""

    feats = brief_features.parse_features(
        _intake_brief(
            "- 3.3 VDC isolation switch. Disconnects the sensor.\n"
            "- Shield ring: diverts leakage.\n"
            "- 3.7 mm clearance. Limits travel.\n",
            heading,
        )
    )
    assert [(f.ident, f.label, f.text) for f in feats] == [
        ("3.1", "3.3 VDC isolation switch", "Disconnects the sensor."),
        ("3.2", "Shield ring", "diverts leakage."),
        ("3.3", "3.7 mm clearance", "Limits travel."),
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.2", "3.3", "union"
    ]


# Units the symbol list does not name: lower case, or joined to a word.
_UNLISTED_UNITS = ("ms", "dB", "psi", "mm-wide", "mm-deep")


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize("first_unit", ["VDC", "mm-wide"])
@pytest.mark.parametrize("last_unit", ["mA", *_UNLISTED_UNITS])
@pytest.mark.parametrize(
    ("neighbour", "neighbour_label", "neighbour_text"),
    [
        ("Shield ring: diverts leakage.", "Shield ring", "diverts leakage."),
        (
            "Clearance is measured at room temperature.",
            "",
            "Clearance is measured at room temperature.",
        ),
    ],
)
def test_measurement_labels_leave_their_neighbour_a_feature(
    heading, first_unit, last_unit, neighbour, neighbour_label, neighbour_text
):
    """Two decimals followed by units are measurements, not numbering."""

    first = f"3.3 {first_unit} isolation switch"
    last = f"3.5 {last_unit} sampling window"
    feats = brief_features.parse_features(
        _intake_brief(
            f"- {first}. Disconnects the sensor.\n"
            f"- {neighbour}\n"
            f"- {last}. Averages the bridge output.\n",
            heading,
        )
    )
    assert [(f.ident, f.label, f.text) for f in feats] == [
        ("3.1", first, "Disconnects the sensor."),
        ("3.2", neighbour_label, neighbour_text),
        ("3.3", last, "Averages the bridge output."),
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.2", "3.3", "union"
    ]


_SHIELD_RING = (
    "Shield ring: diverts leakage.", "Shield ring", "diverts leakage."
)
_CLEARANCE_NOTE = (
    "Clearance is measured at room temperature.",
    "",
    "Clearance is measured at room temperature.",
)

# Units written with a capital: a symbol joined to a modifier, a symbol
# with a qualifier, an abbreviation in capitals, a unit's own name.
_CAPITAL_UNITS = (
    ("MHz-wide", "GHz-wide"),
    ("RPM", "PSI"),
    ("Hz-wide", "MPa-rated"),
    ("Vdc", "Vrms"),
    ("Vpp", "Arms"),
    ("Wh", "MWh"),
    ("Ah", "VA"),
    ("Nm", "MeV"),
    ("Mbit", "GiB"),
    ("Wb", "Gy"),
    ("L", "Mrad"),
    ("BTU", "PSIG"),
    ("CFM", "SCCM"),
    ("PPM", "MSPS"),
    ("RPM-rated", "MPH"),
    ("Volt", "Kilohertz"),
    ("Watts", "Milliamps"),
    ("Megohm", "Gauss"),
)


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize(("first_unit", "last_unit"), _CAPITAL_UNITS)
def test_capitalised_units_leave_a_labelled_neighbour_a_feature(
    heading, first_unit, last_unit
):
    """A capitalised unit is still a measurement, whatever its spelling."""

    first = f"3.3 {first_unit} passband"
    last = f"3.5 {last_unit} tuning range"
    neighbour, neighbour_label, neighbour_text = _SHIELD_RING
    feats = brief_features.parse_features(
        _intake_brief(
            f"- {first}. Rejects nearby carriers.\n"
            f"- {neighbour}\n"
            f"- {last}. Covers the target band.\n",
            heading,
        )
    )
    assert [(f.ident, f.label, f.text) for f in feats] == [
        ("3.1", first, "Rejects nearby carriers."),
        ("3.2", neighbour_label, neighbour_text),
        ("3.3", last, "Covers the target band."),
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.2", "3.3", "union"
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize(
    ("first_unit", "last_unit"),
    [("RPM", "PSI"), ("BTU", "PSIG"), ("CFM", "SCCM"), ("PPM", "MSPS")],
)
@pytest.mark.parametrize(
    ("neighbour", "neighbour_label", "neighbour_text"),
    [_SHIELD_RING, _CLEARANCE_NOTE],
)
def test_units_abbreviated_in_capitals_leave_their_neighbour_a_feature(
    heading, first_unit, last_unit, neighbour, neighbour_label, neighbour_text
):
    """"3.3 RPM" is a speed, not feature 3.3 of an "RPM" inventory."""

    first = f"3.3 {first_unit} limit"
    last = f"3.5 {last_unit} threshold"
    feats = brief_features.parse_features(
        _intake_brief(
            f"- {first}. Caps the spindle speed.\n"
            f"- {neighbour}\n"
            f"- {last}. Vents the tank.\n",
            heading,
        )
    )
    assert [(f.ident, f.label, f.text) for f in feats] == [
        ("3.1", first, "Caps the spindle speed."),
        ("3.2", neighbour_label, neighbour_text),
        ("3.3", last, "Vents the tank."),
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.2", "3.3", "union"
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize(
    ("first_label", "last_label"),
    [
        # One letter before a hyphen names a shape, not a unit.
        ("T-slot retainer", "H-bridge driver"),
        ("V-groove mount", "S-curve ramp"),
        # Acronyms, including ones that share letters with a unit.
        ("PLL clock", "LDO regulator"),
        ("RF front end", "DC offset trim"),
        ("HP filter", "LSB trim network"),
        ("GC-MS interface", "RMS detector"),
        # Words that open like a unit's name or symbol.
        ("Millimeter-wave antenna", "Shield ring"),
        ("Voltage reference", "Wattmeter shunt"),
        ("Hall sensor", "Kelvin sense connection"),
    ],
)
def test_labels_that_resemble_units_keep_their_explicit_ids(
    heading, first_label, last_label
):
    feats = brief_features.parse_features(
        _intake_brief(
            f"- 3.4 {first_label}. Decouples the sensor.\n"
            f"{_LABELLED_NOTES[0]}\n"
            f"- 3.7 {last_label}. Protects the bridge.\n",
            heading,
        )
    )
    assert [(f.ident, f.label, f.text) for f in feats] == [
        ("3.4", first_label, f"Decouples the sensor.\n{_LABELLED_NOTES[0]}"),
        ("3.7", last_label, "Protects the bridge."),
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.4", "3.7", "union"
    ]


# An explicit feature whose label is not a plain "Label. Body" sentence:
# the entry's text, then the label and the body the parser reads from it.
_LABEL_FORMS = (
    ("**{}** decouples the sensor.", "{}", "decouples the sensor."),
    ("{}: decouples the sensor.", "", "{}: decouples the sensor."),
    ("{} decouples the sensor.", "", "{} decouples the sensor."),
)


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize(("entry", "label", "body"), _LABEL_FORMS)
@pytest.mark.parametrize(
    ("first_label", "last_label"),
    [("Isolation slot", "Shield ring"), ("ADC input", "DAC output")],
)
@pytest.mark.parametrize(
    "note",
    ["- Clearance is measured at room temperature.", *_LABELLED_NOTES[:2]],
)
def test_explicit_features_keep_ids_whatever_form_their_label_takes(
    heading, entry, label, body, first_label, last_label, note
):
    feats = brief_features.parse_features(
        _intake_brief(
            f"- 3.4 {entry.format(first_label)}\n"
            f"{note}\n"
            f"- 3.7 {entry.format(last_label)}\n",
            heading,
        )
    )
    assert [(f.ident, f.label, f.text) for f in feats] == [
        (
            "3.4",
            label.format(first_label),
            f"{body.format(first_label)}\n{note}",
        ),
        ("3.7", label.format(last_label), body.format(last_label)),
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.4", "3.7", "union"
    ]


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
@pytest.mark.parametrize(
    ("entry", "label", "body"),
    [
        (
            "**Shield ring** diverts leakage.",
            "Shield ring",
            "diverts leakage.",
        ),
        (
            "RPM governor: regulates the motor.",
            "",
            "RPM governor: regulates the motor.",
        ),
        (
            "DAC output: drives the trim node.",
            "",
            "DAC output: drives the trim node.",
        ),
    ],
)
def test_established_inventory_keeps_a_label_led_bullet_after_a_note(
    heading, entry, label, body
):
    feats = brief_features.parse_features(
        _intake_brief(
            "- 3.1 **Isolation slot.** Decouples the sensor.\n"
            "- Clearance is measured at room temperature.\n"
            f"- 3.4 {entry}\n",
            heading,
        )
    )
    assert [(f.ident, f.label, f.text) for f in feats] == [
        (
            "3.1",
            "Isolation slot",
            "Decouples the sensor.\n"
            "- Clearance is measured at room temperature.",
        ),
        ("3.4", label, body),
    ]


def test_intake_bullet_label_runs_to_the_first_colon():
    feats = brief_features.parse_features(INTAKE_BRIEF_TEXT)
    assert feats[0].text == (
        "the bridge supply is divided into a constant-current leg and a "
        "PTAT leg. It cancels span drift without firmware."
    )
    assert feats[0].terms[:3] == ["split-path", "excitation", "network"]
    assert "leg" in feats[0].terms


def test_intake_bullet_without_a_colon_takes_its_leading_sentence_as_label():
    feats = brief_features.parse_features(
        _intake_brief(
            "- Single trim-once span resistor sets span at room temperature. "
            "No temperature soak is needed.\n"
        )
    )
    assert [f.ident for f in feats] == ["3.1"]
    assert feats[0].label == (
        "Single trim-once span resistor sets span at room temperature"
    )
    assert feats[0].text == "No temperature soak is needed."


@pytest.mark.parametrize(
    ("opening", "continuation", "label"),
    [
        (
            "Split-path excitation diverts current around the bridge.",
            "Drift compensation improves calibration accuracy "
            "across ambient conditions.",
            "Split-path excitation diverts current around the bridge",
        ),
        (
            "Split-path", "excitation network: balances drift.",
            "Split-path excitation network",
        ),
        (
            "**Split-path", "excitation network.** Balances drift.",
            "Split-path excitation network",
        ),
        (
            "3.7 **mm**", "clearance: decouples the sensor.",
            "3.7 **mm** clearance",
        ),
        ("3.4 **Isolation", "slot.** Decouples the sensor.", "Isolation slot"),
    ],
)
@pytest.mark.parametrize("wrap", ["\n  ", "\n"])
def test_intake_wrap_preserves_label_and_query(
    opening, continuation, label, wrap
):
    def parse(separator):
        return brief_features.parse_features(
            _intake_brief(f"- {opening}{separator}{continuation}\n")
        )

    unwrapped = parse(" ")
    wrapped = parse(wrap)
    assert wrapped[0].label == unwrapped[0].label == label
    assert query.build_queries(wrapped) == query.build_queries(unwrapped)


@pytest.mark.parametrize("boundary", ["\n\n  ", "\n  - ", "\n  > "])
def test_intake_label_stays_within_the_opening_paragraph(boundary):
    detail = "Rationale: reduces drift\n    across ambient conditions."
    feats = brief_features.parse_features(
        _intake_brief(f"- Isolation slot{boundary}{detail}\n")
    )
    assert len(feats) == 1
    assert feats[0].label == ""
    assert feats[0].text == f"Isolation slot{boundary}{detail}"


def test_intake_bullet_label_stops_at_a_sentence_end():
    feats = brief_features.parse_features(
        _intake_brief(
            "- It cancels span drift. The supply splits: a constant-current "
            "leg and a PTAT leg.\n"
        )
    )
    assert feats[0].label == "It cancels span drift"
    assert feats[0].text == (
        "The supply splits: a constant-current leg and a PTAT leg."
    )


def test_intake_bullet_with_a_bold_label_keeps_it():
    feats = brief_features.parse_features(
        _intake_brief(
            "- **Split-path excitation network.** The bridge supply is "
            "divided into a constant-current leg and a PTAT leg.\n"
        )
    )
    assert feats[0].label == "Split-path excitation network"
    assert feats[0].text == (
        "The bridge supply is divided into a constant-current leg and a "
        "PTAT leg."
    )


def test_intake_bullet_label_over_90_characters_is_not_a_label():
    text = (
        "The bridge supply is divided into a constant-current leg and a PTAT "
        "leg whose ratio is set by a single ratio resistor: this cancels span "
        "drift. No firmware is needed."
    )
    feats = brief_features.parse_features(_intake_brief(f"- {text}\n"))
    assert feats[0].label == ""
    assert feats[0].text == text


def test_ratio_colon_inside_an_intake_bullet_does_not_end_the_label():
    feats = brief_features.parse_features(
        _intake_brief("- A 2:1 leg ratio: cancels span drift.\n")
    )
    assert feats[0].label == "A 2:1 leg ratio"
    assert feats[0].text == "cancels span drift."


def test_nested_intake_bullets_extend_their_parent_feature():
    feats = brief_features.parse_features(
        _intake_brief(
            "- Split-path excitation network: the bridge supply is divided "
            "into a constant-current leg and a PTAT leg.\n"
            "  - Why it matters: it cancels span drift without firmware.\n"
            "- Self-referencing offset node: a tap from a matched dummy "
            "half-bridge is summed into the output.\n"
        )
    )
    assert [f.ident for f in feats] == ["3.1", "3.2"]
    assert "cancels span drift without firmware" in feats[0].text
    assert "cancels span drift" not in feats[1].text


def test_intake_numbered_list_items_are_read_like_bullets():
    feats = brief_features.parse_features(
        _intake_brief(
            "1. Split-path excitation network: cancels span drift.\n"
            "2. Self-referencing offset node: removes offset drift.\n"
        )
    )
    assert [f.ident for f in feats] == ["3.1", "3.2"]


def test_numbered_entries_in_the_section_take_precedence_over_bullets():
    feats = brief_features.parse_features(
        _intake_brief(
            "3.1 **Split-path excitation network.** Cancels span drift.\n"
            "3.2 **Self-referencing offset node.** Removes offset drift.\n"
            "- Single trim-once span resistor: sets span at room temperature."
            "\n"
        )
    )
    assert [f.ident for f in feats] == ["3.1", "3.2"]
    assert "room temperature" in feats[1].text


@pytest.mark.parametrize("indent", ["  ", ""])
def test_intake_bare_numbered_features_with_supporting_bullets(indent):
    feats = brief_features.parse_features(
        _intake_brief(
            "3.1 **Split-path network.** Divides bridge excitation.\n"
            f"{indent}- A separate leg cancels drift.\n"
            "3.2 **Shield ring.** Diverts leakage.\n"
            f"{indent}- Grounding it reduces noise.\n"
            "3.3 **Offset node.** Tracks the dummy bridge.\n"
        )
    )
    assert [(f.ident, f.label) for f in feats] == [
        ("3.1", "Split-path network"),
        ("3.2", "Shield ring"),
        ("3.3", "Offset node"),
    ]
    assert "separate leg" in feats[0].text
    assert "Grounding" in feats[1].text
    assert "Grounding" not in feats[0].text
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.2", "3.3", "union"
    ]


def test_intake_mixed_numbered_entries_keep_separate_opening_paragraphs():
    feats = brief_features.parse_features(
        _intake_brief(
            "3.1 **Split-path network.** Divides bridge excitation.\n"
            "- 3.4 **Shield ring.** Diverts leakage.\n"
            "3.7 Offset node. Tracks the dummy bridge.\n"
        )
    )
    assert [(f.ident, f.label) for f in feats] == [
        ("3.1", "Split-path network"),
        ("3.4", "Shield ring"),
        ("3.7", "Offset node"),
    ]
    assert feats[1].text == "Diverts leakage."
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.4", "3.7", "union"
    ]


@pytest.mark.parametrize(
    ("first_marker", "support_indent", "last_marker"),
    [("", "  ", ""), ("- ", "", "- ")],
)
@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
def test_supporting_bullet_preserves_explicit_intake_ids(
    first_marker, support_indent, last_marker, heading
):
    detail = f"{support_indent}- Clearance keeps the lead stationary."
    feats = brief_features.parse_features(
        _intake_brief(
            f"{first_marker}3.1 **Isolation slot.** Decouples the sensor.\n"
            f"{detail}\n"
            "- 3.4) Shield ring. Diverts leakage.\n"
            f"{last_marker}3.7) Offset node. Cancels drift.\n",
            heading,
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.4", "3.7", "union"
    ]
    assert [(f.label, f.text) for f in feats] == [
        ("Isolation slot", f"Decouples the sensor.\n{detail}"),
        ("Shield ring", "Diverts leakage."),
        ("Offset node", "Cancels drift."),
    ]


@pytest.mark.parametrize(
    "continuation",
    [
        "",
        "\n0.4. It prevents saturation.",
        "\n3.7 mm of clearance.",
        "\n3.7 **mm**\nclearance: nominal.",
    ],
)
@pytest.mark.parametrize("delimiter", [")", "."])
def test_list_item_followed_by_consecutive_bare_intake_ids(
    continuation, delimiter
):
    feats = brief_features.parse_features(
        _intake_brief(
            f"- 3.1{delimiter} Isolation slot. Decouples the sensor."
            f"{continuation}\n"
            f"3.4{delimiter} Shield ring. Diverts leakage.\n"
            f"3.7{delimiter} Offset node. Cancels drift.\n"
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.4", "3.7", "union"
    ]
    body = f"Decouples the sensor.{continuation}".replace("\n", " ")
    assert [(f.label, f.text) for f in feats] == [
        ("Isolation slot", body),
        ("Shield ring", "Diverts leakage."),
        ("Offset node", "Cancels drift."),
    ]


@pytest.mark.parametrize(
    ("first", "marker", "middle", "last"),
    [
        ("**Isolation slot.**", "- ", "Shield ring", "**Offset node.**"),
        ("Isolation slot.", "- ", "Shield ring", "**Offset node.**"),
        ("**Isolation slot.**", "- ", "A shield ring", "**Offset node.**"),
        ("**Isolation slot.**", "", "A shield ring", "**Offset node.**"),
        ("Isolation slot.", "- ", "A shield ring", "Offset node."),
        ("Isolation slot.", "", "A shield ring", "Offset node."),
    ],
)
def test_plain_label_in_a_numbered_intake_inventory_keeps_its_query(
    first, marker, middle, last
):
    feats = brief_features.parse_features(
        _intake_brief(
            f"- 3.1 {first} Decouples the sensor.\n"
            f"{marker}3.4 {middle}. Diverts leakage.\n"
            f"- 3.7 {last} Cancels drift.\n"
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.4", "3.7", "union"
    ]
    assert [(f.label, f.text) for f in feats] == [
        ("Isolation slot", "Decouples the sensor."),
        (middle, "Diverts leakage."),
        ("Offset node", "Cancels drift."),
    ]


@pytest.mark.parametrize(
    ("labels", "bold_outer"),
    [
        (("Isolation slot", "pH compensation", "Offset node"), True),
        (("ADC input", "DAC output", "PLL clock"), False),
        (("eFuse trim", "pH compensation", "i-to-v converter"), False),
    ],
)
def test_technical_labels_keep_the_numbered_inventory_ids(labels, bold_outer):
    bodies = (
        "Decouples the sensor.", "Corrects the response.", "Cancels drift.",
    )
    features = ""
    for index, (ident, label, body) in enumerate(
        zip(("3.1", "3.4", "3.7"), labels, bodies)
    ):
        heading = f"**{label}.**" if bold_outer and index != 1 else f"{label}."
        features += f"- {ident} {heading} {body}\n"

    feats = brief_features.parse_features(_intake_brief(features))
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.4", "3.7", "union"
    ]
    assert [(f.label, f.text) for f in feats] == list(zip(labels, bodies))


@pytest.mark.parametrize("unit", ["VDC", "V", "A", "VAC"])
def test_measurement_in_a_plain_label_keeps_all_queries(unit):
    feats = brief_features.parse_features(
        _intake_brief(
            "- Split-path network: balances excitation.\n"
            f"- 3.3 {unit} isolation switch: disconnects the sensor.\n"
            "- Offset node: cancels drift.\n"
        )
    )
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.2", "3.3", "union"
    ]
    assert [(f.label, f.text) for f in feats] == [
        ("Split-path network", "balances excitation."),
        (f"3.3 {unit} isolation switch", "disconnects the sensor."),
        ("Offset node", "cancels drift."),
    ]


@pytest.mark.parametrize("unit", ["V", "GHz", "MPa", "\u03a9"])
def test_capitalised_unit_after_a_decimal_is_not_a_feature_id(unit):
    feats = brief_features.parse_features(
        _intake_brief(
            f"- 3.3 {unit} supply rail: powers the bridge.\n"
            "- Shield ring: diverts leakage.\n"
        )
    )
    assert [(f.ident, f.label) for f in feats] == [
        ("3.1", f"3.3 {unit} supply rail"),
        ("3.2", "Shield ring"),
    ]


def test_intake_list_of_measurement_labels_keeps_their_decimal_prefixes():
    feats = brief_features.parse_features(
        _intake_brief(
            "- 3.3 VDC isolation switch. Disconnects the sensor.\n"
            "- 3.7 mm clearance. Limits travel.\n"
        )
    )
    assert [(f.ident, f.label) for f in feats] == [
        ("3.1", "3.3 VDC isolation switch"),
        ("3.2", "3.7 mm clearance"),
    ]


def test_mixed_bullets_keep_an_inline_bold_unit_in_a_feature_sentence():
    feats = brief_features.parse_features(
        _intake_brief(
            "- Excitation network: balances drift.\n"
            "- 3.7 **mm** clearance limits travel. Decouples the sensor.\n"
        )
    )
    assert [(f.ident, f.label) for f in feats] == [
        ("3.1", "Excitation network"),
        ("3.2", "3.7 **mm** clearance limits travel"),
    ]
    assert feats[1].text == "Decouples the sensor."


def test_empty_feature_section_falls_back_to_the_title_not_the_document():
    feats = brief_features.parse_features(
        _intake_brief("To be confirmed with the inventor.\n")
    )
    assert [f.ident for f in feats] == ["title"]


@pytest.mark.parametrize(
    "heading",
    [
        "## 3. Key inventive features",
        "## Key inventive features",
        "## 3. KEY INVENTIVE FEATURES",
    ],
)
def test_key_inventive_features_heading_is_recognised(heading):
    brief = _intake_brief(
        "- Split-path excitation network: cancels span drift.\n"
    ).replace("## 3. Key inventive features", heading)
    feats = brief_features.parse_features(brief)
    assert [f.ident for f in feats] == ["3.1"]


# The list reported in #1722: a measurement opens the second bullet.
_REPORTED_FEATURES = (
    "- Split-path excitation network: the bridge supply is divided into two "
    "legs.\n"
    "- 0.5 mm isolation slot: the slot decouples the die from package "
    "stress.\n"
    "- Single trim-once span resistor: one thin-film resistor sets span.\n"
)


@pytest.mark.parametrize("heading", _HEADING_SPELLINGS)
def test_feature_inventory_does_not_depend_on_the_heading_spelling(heading):
    feats = brief_features.parse_features(
        _intake_brief(_REPORTED_FEATURES, heading)
    )
    assert [(f.ident, f.label, f.text) for f in feats] == [
        (
            "3.1",
            "Split-path excitation network",
            "the bridge supply is divided into two legs.",
        ),
        (
            "3.2",
            "0.5 mm isolation slot",
            "the slot decouples the die from package stress.",
        ),
        (
            "3.3",
            "Single trim-once span resistor",
            "one thin-film resistor sets span.",
        ),
    ]
    # Ranked terms too, not just ids and labels.
    reference = brief_features.parse_features(
        _intake_brief(_REPORTED_FEATURES)
    )
    assert [(f.ident, f.label, f.text, f.terms) for f in feats] == [
        (f.ident, f.label, f.text, f.terms) for f in reference
    ]
    assert [q.ident for q in query.build_queries(feats)] == [
        "3.1", "3.2", "3.3", "union"
    ]
    assert all("ptat-to-constant-current" not in f.terms for f in feats)


def test_one_query_is_built_per_intake_bullet():
    feats = brief_features.parse_features(INTAKE_BRIEF_TEXT)
    queries = query.build_queries(feats)
    assert [q.ident for q in queries] == ["3.1", "3.2", "3.3", "union"]


# ---------------------------------------------------------------------------
# Fallback tiers
# ---------------------------------------------------------------------------


def test_falls_back_to_whole_document_numbered_scan():
    brief = (
        "---\ntitle: Widget\n---\n\n"
        "## Key ideas\n\n"
        "2.1 **Rotary damper.** A viscous rotary damper limits slew rate.\n"
    )
    feats = brief_features.parse_features(brief)
    assert [f.ident for f in feats] == ["2.1"]
    assert "damper" in feats[0].terms


def test_falls_back_to_frontmatter_title():
    brief = "---\ntitle: Cryogenic Valve Seat Bonding\n---\n\nProse only.\n"
    feats = brief_features.parse_features(brief)
    assert len(feats) == 1
    assert feats[0].ident == "title"
    assert "cryogenic" in feats[0].terms


def test_unparseable_brief_raises_with_actionable_message():
    with pytest.raises(brief_features.BriefFeatureError) as exc:
        brief_features.parse_features("no frontmatter, no features\n")
    assert "--query" in str(exc.value)


def test_missing_brief_file_raises(tmp_path):
    with pytest.raises(brief_features.BriefFeatureError) as exc:
        brief_features.load_features(tmp_path / "BRIEF.md")
    assert "BRIEF.md" in str(exc.value)


def test_load_features_reads_from_disk(tmp_path):
    thread = make_thread(tmp_path)
    feats = brief_features.load_features(thread / "BRIEF.md")
    assert [f.ident for f in feats] == ["3.1", "3.2"]


def test_explicit_query_builds_one_synthetic_feature():
    feats = brief_features.features_from_query(
        "piezoresistive bridge temperature compensation"
    )
    assert len(feats) == 1
    assert feats[0].ident == "q1"
    assert "piezoresistive" in feats[0].terms


def test_query_of_only_stopwords_raises():
    with pytest.raises(brief_features.BriefFeatureError):
        brief_features.features_from_query("the and of for with")


# ---------------------------------------------------------------------------
# Query construction
# ---------------------------------------------------------------------------


def test_build_queries_emits_one_per_feature_plus_union():
    feats = brief_features.parse_features(BRIEF_TEXT)
    queries = query.build_queries(feats)
    assert [q.ident for q in queries] == ["3.1", "3.2", "union"]


def test_no_union_query_for_a_single_feature():
    feats = brief_features.features_from_query("thermal compensation network")
    queries = query.build_queries(feats)
    assert [q.ident for q in queries] == ["q1"]


def test_google_patents_url_is_the_documented_manual_fallback():
    feats = brief_features.features_from_query("thermal compensation")
    url = query.build_queries(feats)[0].google_patents_url
    assert url.startswith("https://patents.google.com/?q=")
    assert "thermal" in url
    assert "compensation" in url


def test_manual_fallback_urls_cover_every_query():
    feats = brief_features.parse_features(BRIEF_TEXT)
    queries = query.build_queries(feats)
    assert len(query.manual_fallback_urls(queries)) == len(queries)
