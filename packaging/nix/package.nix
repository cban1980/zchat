# zchat for Nix. `gui = false` builds only the headless zchat-core bouncer.
{
  lib,
  rustPlatform,
  pkg-config,
  wrapGAppsHook4,
  gtk4,
  libadwaita,
  ruby,
  gui ? true,
}:

rustPlatform.buildRustPackage {
  pname = if gui then "zchat" else "zchat-core";
  version = "0.2.6";

  src = lib.cleanSourceWith {
    src = ../..;
    filter =
      path: type:
      !(lib.hasSuffix "/target" path) && !(lib.hasSuffix "/result" path) && !(lib.hasInfix "/.claude" path);
  };
  cargoLock.lockFile = ../../Cargo.lock;

  buildNoDefaultFeatures = !gui;
  cargoBuildFlags = lib.optionals (!gui) [ "--bin" "zchat-core" ];
  cargoTestFlags = [ "--lib" ];
  checkNoDefaultFeatures = true;

  nativeBuildInputs = lib.optionals gui [
    pkg-config
    wrapGAppsHook4
    rustPlatform.bindgenHook # libclang for rb-sys
    ruby
  ];
  buildInputs = lib.optionals gui [
    gtk4
    libadwaita
    ruby
  ];

  postInstall = lib.optionalString gui ''
    install -Dm644 data/io.github.cban1980.zchat.desktop -t $out/share/applications
    install -Dm644 data/icons/hicolor/scalable/apps/io.github.cban1980.zchat.svg \
      -t $out/share/icons/hicolor/scalable/apps
    install -Dm644 data/icons/hicolor/symbolic/apps/io.github.cban1980.zchat-symbolic.svg \
      -t $out/share/icons/hicolor/symbolic/apps
    install -Dm644 data/io.github.cban1980.zchat.metainfo.xml -t $out/share/metainfo
    install -Dm644 data/scripts/*.rb -t $out/share/zchat/scripts
  '';

  meta = {
    description = "XChat/HexChat-style IRC client with Ruby scripting";
    homepage = "https://github.com/cban1980/zchat";
    license = lib.licenses.gpl2Plus;
    mainProgram = if gui then "zchat" else "zchat-core";
    platforms = if gui then lib.platforms.linux ++ lib.platforms.darwin else lib.platforms.unix;
  };
}
