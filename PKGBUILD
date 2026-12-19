# Maintainer: blvcksyxx
pkgname=boot4bitch-git
pkgver=0.1.0.r1.gb7c871c
pkgrel=1
pkgdesc='Safety-first bootable USB creator built with Rust, Tauri, and Svelte'
arch=('x86_64')
url='https://github.com/blvcksyxx/boot4bitch'
license=('MIT')
provides=('boot4bitch')
conflicts=('boot4bitch')
depends=('webkit2gtk-4.1' 'gtk3' 'libayatana-appindicator' 'polkit')
makedepends=('git' 'rust' 'npm' 'nodejs' 'pkgconf' 'librsvg' 'openssl')
source=("boot4bitch::git+https://github.com/blvcksyxx/boot4bitch.git")
sha256sums=('SKIP')

pkgver() {
  cd "$srcdir/boot4bitch"
  printf '0.1.0.r%s.g%s' "$(git rev-list --count HEAD)" "$(git rev-parse --short HEAD)"
}

build() {
  cd "$srcdir/boot4bitch"
  npm ci
  npm run build
  # GCC LTO objects from makepkg's CFLAGS cannot be linked by rustc's lld,
  # which the ring C build uses for its static crypto library.
  CFLAGS="${CFLAGS//-flto=auto/} -fno-lto" cargo build --release --locked --bin boot4bitch
}

package() {
  cd "$srcdir/boot4bitch"
  install -Dm755 target/release/boot4bitch "$pkgdir/usr/bin/boot4bitch"
  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
  install -Dm644 packaging/arch/boot4bitch.desktop "$pkgdir/usr/share/applications/boot4bitch.desktop"
  install -Dm644 public/assets/icon-small.svg "$pkgdir/usr/share/icons/hicolor/scalable/apps/boot4bitch.svg"
}
