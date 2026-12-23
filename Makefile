APP := target/TetherLitePersonal.app
BIN := $(APP)/Contents/MacOS
SWIFTC := /usr/bin/swiftc -parse-as-library -target arm64-apple-macosx14.0 -warnings-as-errors
MENU := native/Mark.swift native/Presentation.swift native/Menu.swift native/Meter.swift
ICON := target/TetherLite.iconset
export MACOSX_DEPLOYMENT_TARGET := 14.0

.PHONY: app preview test
app: target/TetherLite.icns
	cargo build --release --locked
	mkdir -p $(BIN) $(APP)/Contents/Resources
	cp target/TetherLite.icns $(APP)/Contents/Resources/
	cp native/Info.plist $(APP)/Contents/Info.plist
	cp target/release/tetherlite $(BIN)/tetherlite
	$(SWIFTC) -O $(MENU) -o $(BIN)/TetherLiteMenu
	codesign --force --sign - --options runtime $(BIN)/tetherlite
	codesign --force --sign - --options runtime $(APP)
	codesign --verify --deep --strict $(APP)
	$(BIN)/tetherlite check-build

target/TetherLite.icns: native/Mark.swift
	mkdir -p $(ICON)
	$(SWIFTC) -D ICON_BUILD native/Mark.swift -o target/draw-icon
	target/draw-icon $(ICON)
	/usr/bin/iconutil -c icns -o $@ $(ICON)

preview:
	mkdir -p target/preview
	$(SWIFTC) -D PREVIEW $(MENU) native/Preview.swift -o target/preview/menu
	target/preview/menu target/preview -AppleLanguages '(ko)'
	target/preview/menu target/preview -AppleLanguages '(en)'

test:
	cargo fmt --check
	cargo test --locked
	cargo clippy --locked --all-targets -- -D warnings
	/usr/bin/clang -std=c11 -D_DARWIN_C_SOURCE -fblocks -Wall -Wextra -Werror native/session_test.c -framework SystemConfiguration -framework CoreFoundation -o target/session-test
	codesign --force --sign - --options runtime target/session-test
	target/session-test "$$(codesign --display --verbose=4 target/session-test 2>&1 | sed -n 's/^CDHash=//p')"
	/bin/sh -n native/setup.sh
