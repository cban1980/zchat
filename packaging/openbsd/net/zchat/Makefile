COMMENT =	XChat/HexChat-style IRC client with Ruby scripting

GH_ACCOUNT =	cban1980
GH_PROJECT =	zchat
GH_TAGNAME =	v0.2.6

CATEGORIES =	net x11

HOMEPAGE =	https://github.com/cban1980/zchat
MAINTAINER =	cban1980 <cban1980@users.noreply.github.com>

# GPLv2+
PERMIT_PACKAGE =	Yes

# Headless bouncer only (servers): FLAVOR=no_gui make install
PSEUDO_FLAVORS =	no_gui
FLAVOR ?=

MODULES =		devel/cargo
CONFIGURE_STYLE =	cargo
SEPARATE_BUILD =	Yes

WANTLIB +=		${MODCARGO_WANTLIB}

.include "crates.inc"

.if ${FLAVOR:Mno_gui}
# zchat (the GUI binary) has required-features = ["gui"], so it is skipped.
MODCARGO_NO_DEFAULT_FEATURES =	Yes
.else
MODULES +=		lang/ruby
MODRUBY_BUILDDEP =	Yes
MODRUBY_RUNDEP =	No
# rb-sys: Ruby is called ruby34 here, and bindgen needs libclang.
MAKE_ENV +=		RUBY=${RUBY} LIBCLANG_PATH=${LOCALBASE}/llvm${MODCLANG_VERSION}/lib
MODULES +=		lang/clang
MODCLANG_BUILDDEP =	Yes
BUILD_DEPENDS +=	devel/pkgconf
LIB_DEPENDS +=		x11/gtk+4 \
			x11/libadwaita \
			${MODRUBY_LIB_DEPENDS}
RUN_DEPENDS +=		devel/desktop-file-utils
# WANTLIB: verify with `make port-lib-depends-check`.
WANTLIB +=		${MODRUBY_WANTLIB} adwaita-1 cairo cairo-gobject gdk_pixbuf-2.0 \
			gio-2.0 glib-2.0 gobject-2.0 graphene-1.0 gtk-4 harfbuzz \
			intl pango-1.0 pangocairo-1.0
.endif

do-install:
	${INSTALL_PROGRAM} ${MODCARGO_TARGET_DIR}/release/zchat-core ${PREFIX}/bin/
.if !${FLAVOR:Mno_gui}
	${INSTALL_PROGRAM} ${MODCARGO_TARGET_DIR}/release/zchat ${PREFIX}/bin/
	${INSTALL_DATA_DIR} ${PREFIX}/share/applications \
		${PREFIX}/share/icons/hicolor/scalable/apps ${PREFIX}/share/zchat/scripts \
		${PREFIX}/share/icons/hicolor/symbolic/apps ${PREFIX}/share/metainfo
	${INSTALL_DATA} ${WRKSRC}/data/io.github.cban1980.zchat.desktop \
		${PREFIX}/share/applications/
	${INSTALL_DATA} ${WRKSRC}/data/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg \
		${PREFIX}/share/icons/hicolor/scalable/apps/
	${INSTALL_DATA} ${WRKSRC}/data/icons/hicolor/symbolic/apps/io.github.cban1980.zchat-symbolic.svg \
		${PREFIX}/share/icons/hicolor/symbolic/apps/
	${INSTALL_DATA} ${WRKSRC}/data/io.github.cban1980.zchat.metainfo.xml ${PREFIX}/share/metainfo/
	${INSTALL_DATA} ${WRKSRC}/data/scripts/*.rb ${PREFIX}/share/zchat/scripts/
.endif

.include <bsd.port.mk>
