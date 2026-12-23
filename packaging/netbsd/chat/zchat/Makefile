# $NetBSD$

DISTNAME=	zchat-0.2.6
CATEGORIES=	chat
MASTER_SITES=	${MASTER_SITE_GITHUB:=cban1980/}
GITHUB_TAG=	v${PKGVERSION_NOREV}

MAINTAINER=	cban1980@users.noreply.github.com
HOMEPAGE=	https://github.com/cban1980/zchat
COMMENT=	XChat/HexChat-style IRC client with Ruby scripting, and bouncer core
LICENSE=	gnu-gpl-v2

.include "cargo-depends.mk"
.include "options.mk"

USE_TOOLS+=	pkg-config

RCD_SCRIPTS=	zchat_core
INSTALLATION_DIRS=	bin

do-install:
	${INSTALL_PROGRAM} ${WRKSRC}/target/release/zchat-core ${DESTDIR}${PREFIX}/bin

.include "../../lang/rust/cargo.mk"
.include "../../mk/bsd.pkg.mk"
