# Copyright 2026 Gentoo Authors
# Distributed under the terms of the GNU General Public License v2

EAPI=8

RUST_MIN_VER="1.85.0"
LLVM_COMPAT=( {18..21} )

inherit cargo desktop git-r3 llvm-r1 xdg

DESCRIPTION="XChat/HexChat-style IRC client with Ruby scripting (GTK4/libadwaita)"
HOMEPAGE="https://github.com/cban1980/zchat"
EGIT_REPO_URI="https://github.com/cban1980/zchat.git"

LICENSE="GPL-2+"
# Dependent crate licenses
LICENSE+=" Apache-2.0 BSD ISC MIT Unicode-3.0 Unlicense ZLIB"
SLOT="0"
IUSE="+gui"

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
	gui? (
		virtual/pkgconfig
		$(llvm_gen_dep 'llvm-core/clang:${LLVM_SLOT}')
	)
"

QA_FLAGS_IGNORED="usr/bin/zchat.*"

pkg_setup() {
	use gui && llvm-r1_pkg_setup
	rust_pkg_setup
}

src_unpack() {
	git-r3_src_unpack
	cargo_live_src_unpack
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
