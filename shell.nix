{
  pkgs ? import <nixpkgs> { },
}:
pkgs.mkShell {
  packages = with pkgs; [
    rustc
    cargo

    rustfmt
    clippy
    rust-analyzer
    tombi

    pkg-config
    gtk4
    gtk4-layer-shell
  ];
  LD_LIBRARY_PATH =
    with pkgs;
    lib.makeLibraryPath [
      gtk4-layer-shell
    ];
}
