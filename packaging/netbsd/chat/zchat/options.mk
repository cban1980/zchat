# $NetBSD$

PKG_OPTIONS_VAR=	PKG_OPTIONS.zchat
PKG_SUPPORTED_OPTIONS=	gui
PKG_SUGGESTED_OPTIONS=	gui

.include "../../mk/bsd.options.mk"

PLIST_VARS+=	gui

.if !empty(PKG_OPTIONS:Mgui)
PLIST.gui=	yes
INSTALLATION_DIRS+=	share/applications share/icons/hicolor/scalable/apps \
			share/zchat/scripts share/icons/hicolor/symbolic/apps share/metainfo
# rb-sys: Ruby binary is ruby${RUBY_VER}; bindgen needs libclang.
MAKE_ENV+=	RUBY=${RUBY} LIBCLANG_PATH=${BUILDLINK_PREFIX.clang}/lib
BUILD_DEPENDS+=	clang-[0-9]*:../../lang/clang
.include "../../lang/ruby/buildlink3.mk"
.include "../../x11/gtk4/buildlink3.mk"
.include "../../x11/libadwaita/buildlink3.mk"
post-install:
	${INSTALL_PROGRAM} ${WRKSRC}/target/release/zchat ${DESTDIR}${PREFIX}/bin
	${INSTALL_DATA} ${WRKSRC}/data/io.github.cban1980.zchat.desktop \
		${DESTDIR}${PREFIX}/share/applications
	${INSTALL_DATA} ${WRKSRC}/data/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg \
		${DESTDIR}${PREFIX}/share/icons/hicolor/scalable/apps
	${INSTALL_DATA} ${WRKSRC}/data/icons/hicolor/symbolic/apps/io.github.cban1980.zchat-symbolic.svg \
		${DESTDIR}${PREFIX}/share/icons/hicolor/symbolic/apps
	${INSTALL_DATA} ${WRKSRC}/data/io.github.cban1980.zchat.metainfo.xml \
		${DESTDIR}${PREFIX}/share/metainfo
	${INSTALL_DATA} ${WRKSRC}/data/scripts/*.rb ${DESTDIR}${PREFIX}/share/zchat/scripts
.else
CARGO_NO_DEFAULT_FEATURES=	yes
.endif
