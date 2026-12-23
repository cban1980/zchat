PORTNAME=	zchat
DISTVERSIONPREFIX=	v
DISTVERSION=	0.2.6
CATEGORIES=	net-im irc

MAINTAINER=	cban1980@users.noreply.github.com
COMMENT=	XChat/HexChat-style IRC client with Ruby scripting, and its bouncer core
WWW=		https://github.com/cban1980/zchat

LICENSE=	GPLv2+
LICENSE_FILE=	${WRKSRC}/LICENSE

USES=		cargo
USE_GITHUB=	yes
GH_ACCOUNT=	cban1980
USE_RC_SUBR=	zchat_core

CARGO_INSTALL=	no
CARGO_TEST_ARGS=	--lib

OPTIONS_DEFINE=		GUI
OPTIONS_DEFAULT=	GUI
GUI_DESC=		GTK4/libadwaita client (off: headless zchat-core only)

GUI_USES=		desktop-file-utils gnome llvm:build pkgconfig ruby
GUI_USE=		GNOME=gtk40,libadwaita

.include <bsd.port.options.mk>

.if ${PORT_OPTIONS:MGUI}
# rb-sys finds Ruby via $RUBY (FreeBSD names it ruby34 etc.) and libclang for bindgen.
MAKE_ENV+=	RUBY=${RUBY} LIBCLANG_PATH=${LLVM_PREFIX}/lib
.else
CARGO_FEATURES=	--no-default-features
CARGO_BUILD_ARGS+=	--bin zchat-core
.endif

do-install:
	${INSTALL_PROGRAM} ${CARGO_TARGET_DIR}/${CARGO_BUILD_TARGET}/release/zchat-core ${STAGEDIR}${PREFIX}/bin

do-install-GUI-on:
	${INSTALL_PROGRAM} ${CARGO_TARGET_DIR}/${CARGO_BUILD_TARGET}/release/zchat ${STAGEDIR}${PREFIX}/bin
	${INSTALL_DATA} ${WRKSRC}/data/io.github.cban1980.zchat.desktop \
		${STAGEDIR}${PREFIX}/share/applications
	@${MKDIR} ${STAGEDIR}${PREFIX}/share/icons/hicolor/scalable/apps
	${INSTALL_DATA} ${WRKSRC}/data/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg \
		${STAGEDIR}${PREFIX}/share/icons/hicolor/scalable/apps
	@${MKDIR} ${STAGEDIR}${PREFIX}/share/icons/hicolor/symbolic/apps ${STAGEDIR}${PREFIX}/share/metainfo
	${INSTALL_DATA} ${WRKSRC}/data/icons/hicolor/symbolic/apps/io.github.cban1980.zchat-symbolic.svg \
		${STAGEDIR}${PREFIX}/share/icons/hicolor/symbolic/apps
	${INSTALL_DATA} ${WRKSRC}/data/io.github.cban1980.zchat.metainfo.xml ${STAGEDIR}${PREFIX}/share/metainfo
	@${MKDIR} ${STAGEDIR}${DATADIR}/scripts
	${INSTALL_DATA} ${WRKSRC}/data/scripts/*.rb ${STAGEDIR}${DATADIR}/scripts

.include "${.CURDIR}/Makefile.crates"
.include <bsd.port.mk>
