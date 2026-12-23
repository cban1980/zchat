# Copyright 2026 Gentoo Authors
# Distributed under the terms of the GNU General Public License v2

# zchat at a release, built from the release's source and vendored-crates
# tarballs, plus the static bouncer cores (x86_64, aarch64, armv7, riscv64,
# ppc64le, loongarch64, s390x) that its setup assistant uploads to servers.
#
# The repository is private for now, so Portage can't download the files:
# see pkg_nofetch. Put this ebuild in a local overlay (with files/ and
# metadata.xml), run `ebuild zchat-0.2.5.ebuild manifest`, then emerge.

EAPI=8

RUST_MIN_VER="1.85.0"
LLVM_COMPAT=( {18..21} )

inherit cargo desktop llvm-r1 xdg

DESCRIPTION="XChat/HexChat-style IRC client with Ruby scripting (GTK4/libadwaita)"
HOMEPAGE="https://github.com/cban1980/zchat"
REL="https://github.com/cban1980/zchat/releases/download/v${PV}"
SRC_URI="
	${REL}/${P}.tar.gz
	${REL}/${P}-crates.tar.xz
	gui? ( ${REL}/zchat-cores-${PV}-linux.tar.gz )
"

LICENSE="GPL-2+"
# Dependent crate licenses
LICENSE+=" Apache-2.0 BSD ISC MIT Unicode-3.0 Unlicense ZLIB"
SLOT="0"
KEYWORDS="~amd64"
IUSE="+gui"
RESTRICT="fetch"

DEPEND="
	gui? (
		>=gui-libs/gtk-4.12:4
		>=gui-libs/libadwaita-1.6:1
		dev-lang/ruby:=
	)
"
RDEPEND="${DEPEND}
	gui? ( virtual/openssh )
"
BDEPEND="
	virtual/pkgconfig
	gui? ( $(llvm_gen_dep 'llvm-core/clang:${LLVM_SLOT}') )
"

# The bundled cores are static binaries for other machines.
QA_PREBUILT="usr/lib/zchat/zchat-core-*"
QA_FLAGS_IGNORED="usr/bin/zchat.*"

pkg_nofetch() {
	einfo "The zchat repository is private: download the release files with"
	einfo "the GitHub CLI into your DISTDIR, then emerge again:"
	einfo
	einfo "  cd \"\$(portageq distdir)\""
	einfo "  gh release download v${PV} -R cban1980/zchat \\"
	einfo "    -p '${P}.tar.gz' -p '${P}-crates.tar.xz' \\"
	einfo "    -p 'zchat-cores-${PV}-linux.tar.gz'"
}

pkg_setup() {
	use gui && llvm-r1_pkg_setup
	rust_pkg_setup
}

src_unpack() {
	# The crates come vendored in one tarball (vendor/<crate>-<ver>/).
	cargo_src_unpack
	mkdir -p "${ECARGO_VENDOR}" || die
	mv "${WORKDIR}"/vendor/* "${ECARGO_VENDOR}"/ || die
}

src_configure() {
	local myfeatures=( $(usev gui) )
	cargo_src_configure --no-default-features
}

src_compile() {
	# Ruby is found via `ruby` on PATH (eselect ruby) by rb-sys.
	cargo_src_compile
}

src_test() {
	cargo_src_test --lib
}

src_install() {
	dobin "$(cargo_target_dir)"/zchat-core
	newinitd "${FILESDIR}"/zchat-core.initd zchat-core
	newconfd "${FILESDIR}"/zchat-core.confd zchat-core
	if use gui; then
		dobin "$(cargo_target_dir)"/zchat
		exeinto /usr/lib/zchat
		doexe "${WORKDIR}"/zchat-cores-${PV}/zchat-core-*
		domenu data/io.github.cban1980.zchat.desktop
		doicon -s scalable data/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg
		doicon -s symbolic data/icons/hicolor/symbolic/apps/io.github.cban1980.zchat-symbolic.svg
		insinto /usr/share/metainfo
		doins data/io.github.cban1980.zchat.metainfo.xml
		insinto /usr/share/zchat/scripts
		doins data/scripts/*.rb
	fi
	dodoc README.md
}
