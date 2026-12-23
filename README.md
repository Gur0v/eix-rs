# eix-rs

Search and query ebuilds, rewritten in Rust.

This is a port of [eix](https://github.com/vaeth/eix) with the same options, configuration,
output and database format. It doesn't need C++, protobuf or autotools, but you still get to
compile it yourself.

## Requirements

| Package | Needed for |
|---|---|
| `>=dev-lang/rust-1.89` or `rust-bin` | building |
| `sys-devel/gettext` | building the translations |
| `dev-db/sqlite` | the sqlite cache methods (optional) |
| `app-shells/push`, `app-shells/quoter` | `eix-sync`, `eix-remote` and other scripts |

```sh
emerge --ask --noreplace sys-devel/gettext dev-db/sqlite app-shells/push app-shells/quoter
```

## Installation

There is no ebuild yet, so you build it with `make`:

```sh
git clone https://github.com/Gur0v/eix-rs
cd eix-rs
make CFG_ARCH_DEFAULT="$(portageq envvar ARCH)"
```

It installs the same files as `app-portage/eix`, so unmerge that first. Unmerging also deletes
`/var/cache/eix`. Run these as root, with the same `CFG_` variables as before:

```sh
emerge --ask --unmerge app-portage/eix
make install CFG_ARCH_DEFAULT="$(portageq envvar ARCH)"
install -Dm644 tmpfiles.d/eix.conf /usr/lib/tmpfiles.d/eix.conf
systemd-tmpfiles --create eix.conf    # also available on OpenRC
eix-update
```

### Update after every sync

To run `eix-update` after each `emerge --sync` or `emaint sync`, link `eix-postsync` into
Portage's hook directory as root:

```sh
mkdir -p /etc/portage/postsync.d
ln -s /usr/bin/eix-postsync /etc/portage/postsync.d/50-eix-postsync
```

It keeps the old database, so `eix-diff` can show you what the sync changed.

### Build options

| USE flag of `app-portage/eix` | Here |
|---|---|
| `sqlite` | on; disable with `make CARGOFLAGS=--no-default-features` |
| `nls` | always on |
| `doc` | `make install-doc` (without the generated HTML pages) |

You can set `PREFIX` and `DESTDIR`. The other build-time defaults are listed in `src/config.rs`;
set them as `CFG_<NAME>`.

## Usage

```sh
eix vim                             # search by name
eix -c -C app-editors               # list a category, compact
eix -Iuc                            # installed packages with an upgrade
eix -c --installed-with-use wayland # installed with USE=wayland
eix -Ic --installed-from-overlay guru
eix-update                          # rebuild the database
eix-diff                            # what changed since the previous database
```

See `man eix` for the rest. Your `/etc/eixrc` and `~/.eixrc` work unchanged.

## Differences from eix

- Ebuilds with non-ASCII characters use their md5-cache. The original gets their checksum wrong,
  so it parses or executes them.
- `--fuzzy` uses the real Levenshtein distance, so its results differ.
- Cache method `eix::<overlay>` doesn't crash if the overlay is missing.
- An empty `EAPI_REGEX` doesn't warn about files that aren't ebuilds.
- Invalid UTF-8 is printed with replacement characters.

## Contributing

Run `make check` before you send a patch, and use
[Conventional Commits](https://www.conventionalcommits.org/).
Please report bugs [here](https://github.com/Gur0v/eix-rs/issues), not to Gentoo or the original eix.

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). Some files copied from eix carry their own GPL v2 notice.
[AUTHORS](AUTHORS) lists the authors of the original eix.
