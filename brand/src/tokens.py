"""Raspel design tokens. Single source of truth for every generated asset.

Edit values here, then run `make` from the package root.
"""

# Neutrals: graphite (hidden) to paper (exposed).
INK = "#121418"        # primary ink, light-mode text and marks
GRAPHITE = "#23272E"   # dark surfaces, secondary ink
IRON = "#3A404A"       # dark-mode rules
STEEL = "#666E7A"      # secondary text, baseline cells (4.6:1 on paper)
ASH = "#C9CCD1"        # rules on paper
PAPER = "#F4F2EC"      # light surface
WHITE = "#FFFFFF"
NIGHT = "#0D0F12"      # dark surface

# Layout blue: the machinist's marking dye. It covers metal so that only the
# scribed line shows. In Raspel it marks what a policy permits to be seen.
BLUE = "#2E4BE0"
BLUE_DARK_MODE = "#7D8DFF"
BLUE_TINT = "#DDE2FB"
BLUE_TINT_DARK = "#1E2550"

# Witness vermilion: used only for a violation and its witness.
WITNESS = "#E8462B"
WITNESS_DARK_MODE = "#FF6B4F"
WITNESS_TEXT = "#C4381F"  # vermilion for small text on light backgrounds (4.8:1 on paper)

LIGHT = dict(bg=PAPER, surface=WHITE, ink=INK, ink2=STEEL, rule=ASH,
             blue=BLUE, tint=BLUE_TINT, witness=WITNESS, witness_text=WITNESS_TEXT, mute="#E6E3DB")
DARK = dict(bg=NIGHT, surface="#15181D", ink="#ECEAE4", ink2="#98A0AB", rule=IRON,
            blue=BLUE_DARK_MODE, tint=BLUE_TINT_DARK, witness=WITNESS_DARK_MODE, witness_text=WITNESS_DARK_MODE, mute="#1C2026")

SANS = "'IBM Plex Sans', 'Helvetica Neue', Helvetica, Arial, sans-serif"
# No monospace in the identity. Code, values and labels use Plex Sans; numbers
# use tabular figures where they line up in columns.
MONO = SANS
SERIF = "'CMU Concrete', 'Iowan Old Style', Georgia, serif"
MATH = "'CMU Concrete', 'Cambria Math', 'STIX Two Math', Georgia, serif"
