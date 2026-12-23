# Builds with cargo and installs the same files as the original.
# All variables can be overridden, e.g.: make install PREFIX=/usr/local DESTDIR=/tmp/image

PREFIX = /usr
BINDIR = $(PREFIX)/bin
DATADIR = $(PREFIX)/share
MANDIR = $(DATADIR)/man
DOCDIR = $(DATADIR)/doc/eix
ZSH_COMPLETION = $(DATADIR)/zsh/site-functions
SH_SHEBANG = /usr/bin/env sh
DEFAULT_REMOTE_PATH1 = http://gpo.zugaina.org/eix_cache/eix-cache.tbz2
DEFAULT_REMOTE_PATH2 = http://dev.gentooexperimental.org/eix_cache/eix-caches.tbz2
CARGO = cargo
CARGOFLAGS =

# The defaults of the program, see src/config.rs for the others:
# these are used only for building, as in: make CFG_EIX_USER=root
export CFG_SYSCONFDIR = /etc
export CFG_LOCALEDIR = $(DATADIR)/locale
export CFG_EPREFIX_DEFAULT =
export CFG_PORTDIR_CACHE_METHOD = metadata-md5-or-flat
export CFG_EIX_CACHEFILE = /var/cache/eix/portage.eix
export CFG_EIX_PREVIOUS = /var/cache/eix/previous.eix
export CFG_EIX_REMOTECACHEFILE1 = /var/cache/eix/remote.eix
export CFG_EIX_REMOTECACHEFILE2 = /var/cache/eix/remote2.eix
export CFG_EIX_REMOTEARCHIVE1 = /var/cache/eix/remote.tar.bz2
export CFG_EIX_REMOTEARCHIVE2 = /var/cache/eix/remote2.tar.bz2
export CFG_LEVENSHTEIN_DISTANCE_DEFAULT = 2

VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
OUT = target/share
SCRIPTS = eix-etcat eix-installed eix-installed-after eix-postsync eix-remote eix-sync eix-test-obsolete
LINKS = eix-diff eix-drop-permissions eix-header eix-update masked-packages versionsort
LANGUAGES = de ru

CFG_SUBST = SYSCONFDIR EPREFIX_DEFAULT PORTDIR_CACHE_METHOD EIX_CACHEFILE EIX_PREVIOUS EIX_REMOTECACHEFILE1 \
	EIX_REMOTECACHEFILE2 EIX_REMOTEARCHIVE1 EIX_REMOTEARCHIVE2 LEVENSHTEIN_DISTANCE_DEFAULT
SUBST = sed $(foreach v,$(CFG_SUBST),-e 's|@$(v)@|$(CFG_$(v))|g') \
	-e 's|@BINDIR@|$(BINDIR)|g' -e 's|@USE_NLS@|yes|g' -e 's|@TEXTDOMAIN@|eix|g' \
	-e 's|@TEXTDOMAINDIR@|$(CFG_LOCALEDIR)|g' -e 's|@PACKAGE_STRING@|eix $(VERSION)|g' \
	-e 's|@PACKAGE_BUGREPORT@|https://github.com/Gur0v/eix-rs/issues/|g' \
	-e 's|@PACKAGE_URL@|https://github.com/Gur0v/eix-rs/|g' \
	-e 's|@DEFAULT_REMOTE_PATH1@|$(DEFAULT_REMOTE_PATH1)|g' \
	-e 's|@DEFAULT_REMOTE_PATH2@|$(DEFAULT_REMOTE_PATH2)|g' \
	-e 's|@CURRENT@|$(DB_VERSION)|g' -e 's|@CURRENTXML@|$(XML_VERSION)|g'
DB_VERSION = $(shell sed -n 's/^pub const CURRENT: .* = \(.*\);/\1/p' src/db.rs)
XML_VERSION = $(shell sed -n 's/^const CURRENT: .* = \(.*\);/\1/p' src/output/xml.rs)
# The paths which the scripts use when they are run from the source directory
SCRIPT_SUBST = sed -e "s,\./eix-functions\.sh\.in,'$(BINDIR)/eix-functions.sh',g" \
	-e "s,\./eix-drop-permissions,'$(BINDIR)/eix-drop-permissions',g" \
	-e "s,\./eix-postsync\.sh\.in,'$(BINDIR)/eix-postsync',g" \
	-e "s,\./eix-remote\.sh\.in,'$(BINDIR)/eix-remote',g" \
	-e 's,^\#!/usr/bin/env sh$$,\#!$(SH_SHEBANG),g'
# The markup and umlauts of the manpages
MAN_SUBST = LC_ALL=C sed -e 's/$$Date:[^,]*, *\([^)]*\)[^\$$]*\$$/\1/' \
	-e 's,\([BI]\)<\([^>]\+\)>,\\f\1\2\\fR,g' \
	-e 's/\xc3\x84/\\(:A/g' -e 's/\xc3\x96/\\(:O/g' -e 's/\xc3\x9c/\\(:U/g' \
	-e 's/\xc3\xa4/\\(:a/g' -e 's/\xc3\xb6/\\(:o/g' -e 's/\xc3\xbc/\\(:u/g' \
	-e 's/\xc3\x9f/\\(ss/g'

.PHONY: all bin data check install install-doc clean

all: bin data

bin:
	$(CARGO) build --release $(CARGOFLAGS)

# Always made anew, since the result depends on the variables.
data:
	mkdir -p $(OUT)
	set -e; for i in $(SCRIPTS) eix-functions; do \
		$(SCRIPT_SUBST) scripts/$$i.sh.in | $(SUBST) > $(OUT)/$$i; done
	$(SCRIPT_SUBST) zsh/_eix.in | $(SUBST) > $(OUT)/_eix
	echo '#!$(CFG_EPREFIX_DEFAULT)/bin/cat $(DATADIR)/eix/eix-functions' > $(OUT)/eix-functions.sh
	$(SUBST) etc/00-eixrc.in > $(OUT)/00-eixrc
	set -e; for i in eix-db.txt eix-xml.txt eix-xml.xsd; do $(SUBST) doc/$$i.in > $(OUT)/$$i; done
	set -e; for i in en $(LANGUAGES); do $(SUBST) manpage/$$i-eix.1.in | $(MAN_SUBST) > $(OUT)/$$i.1; done
	set -e; for i in $(LANGUAGES); do msgfmt -o $(OUT)/$$i.mo po/$$i.po; done

check:
	$(CARGO) test $(CARGOFLAGS)

install: all
	install -d $(DESTDIR)$(BINDIR) $(DESTDIR)$(ZSH_COMPLETION)
	install -m755 target/release/eix $(addprefix $(OUT)/,$(SCRIPTS) eix-functions.sh) $(DESTDIR)$(BINDIR)
	set -e; for i in $(LINKS); do ln -sf eix $(DESTDIR)$(BINDIR)/$$i; done
	install -Dm644 $(OUT)/eix-functions $(DESTDIR)$(DATADIR)/eix/eix-functions
	install -m644 $(OUT)/_eix $(filter-out %.in,$(wildcard zsh/_*)) $(DESTDIR)$(ZSH_COMPLETION)
	install -Dm644 $(OUT)/00-eixrc $(DESTDIR)$(CFG_SYSCONFDIR)/eixrc/00-eixrc
	install -Dm644 $(OUT)/en.1 $(DESTDIR)$(MANDIR)/man1/eix.1
	set -e; for i in $(LANGUAGES); do \
		install -Dm644 $(OUT)/$$i.1 $(DESTDIR)$(MANDIR)/$$i/man1/eix.1; \
		install -Dm644 $(OUT)/$$i.mo $(DESTDIR)$(CFG_LOCALEDIR)/$$i/LC_MESSAGES/eix.mo; done

install-doc: data
	install -d $(DESTDIR)$(DOCDIR)/html
	install -m644 $(OUT)/eix-db.txt $(OUT)/eix-xml.txt $(DESTDIR)$(DOCDIR)
	install -m644 $(OUT)/eix-xml.xsd $(DESTDIR)$(DOCDIR)/html

clean:
	$(CARGO) clean
