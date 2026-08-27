# Thin wrapper: install.sh holds the actual install logic so that the project
# can be built and installed on a machine without make (Void ships cargo
# without base-devel).

CARGO      ?= cargo
CARGOFLAGS ?= --release

.PHONY: all build test check clean install uninstall

all: build

build:
	$(CARGO) build $(CARGOFLAGS)

test check:
	$(CARGO) test

clean:
	$(CARGO) clean
	rm -f data/org.freedesktop.impl.portal.desktop.void.service

install: build
	./install.sh

uninstall:
	./uninstall.sh
