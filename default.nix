{
  lib,
  rustPlatform,
  pkg-config,
  gtk4,
  gtk4-layer-shell,
}:

let
  name = "nirir_bar";
in
rustPlatform.buildRustPackage {
  name = name;
  version = "0.1.0";

  src = ./.;

  cargoHash = "sha256-if0zP46ZjwFxbsQv97UiPQp76FqoH6XgoQGrspxqb1M=";

  nativeBuildInputs = [
    pkg-config
  ];

  buildInputs = [
    gtk4
    gtk4-layer-shell
  ];

  meta = {
    description = "A status bar for viewing and manipulating workspaces and their apps for Niri.";
    repository = "https://github.com/tannerweber/nirir_bar";
    license = lib.licenses.gpl3Plus;
  };
}
