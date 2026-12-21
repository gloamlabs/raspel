# Rebuild the Raspel identity from source. Run from the repository root:
#   make -C brand
# Requirements: Python 3.9+ (standard library only). `png` also needs Chrome or Chromium.

PYTHON ?= python3
ROOT := $(abspath ..)
CHROME ?= $(shell command -v chromium 2>/dev/null || command -v google-chrome 2>/dev/null || echo "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")

.PHONY: all check logos diagrams png

all: check logos diagrams

check:
	$(PYTHON) src/contrast.py

logos:
	$(PYTHON) src/build_brand.py

diagrams:
	$(PYTHON) $(ROOT)/diagrams/src/build_diagrams.py

png: logos
	"$(CHROME)" --headless --disable-gpu --hide-scrollbars --window-size=1280,640 \
	  --screenshot="$(ROOT)/assets/social-preview.png" "file://$(ROOT)/assets/social-preview.svg"
