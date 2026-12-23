# eix in Rust

A port of [eix](https://github.com/vaeth/eix) 0.36.9: search and query Gentoo's ebuilds.
It contains `eix`, `eix-update`, `eix-diff`, `eix-header`, `eix-drop-permissions`,
`masked-packages` and `versionsort` as one binary, which looks at the name it is called by.
The shell scripts (`eix-sync` etc.), manpages, translations and completions are those of the original.
Options, configuration, output and the database format are the same: both versions can read
each other's database.

## Build and install

    git clone https://github.com/Gur0v/eix-rs
    cd eix-rs

This needs a Rust toolchain, `msgfmt` (gettext) and libsqlite3.

    make
    make install                    # PREFIX=/usr, DESTDIR= can be overridden
    make CARGOFLAGS=--no-default-features   # without the sqlite cache methods

As with the original, `bash/eix` (completion) and `tmpfiles.d/eix.conf` (creates
`/var/cache/eix`) are left for the package manager to install.
Some scripts need [push](https://github.com/vaeth/push) and [quoter](https://github.com/vaeth/quoter).

Defaults like `EIX_USER` or `PORTAGE_ROOTPATH_DEFAULT` can be set when building, see `src/config.rs`:

    make CFG_EIX_USER=root CFG_ARCH_DEFAULT=amd64

The tests are run with `make check`.

## Differences from the original

These are bugs of the original which are not reproduced:

- Its MD5 sum is wrong for ebuilds with non-ASCII characters, so their metadata cache is ignored
  and they are parsed or executed instead.
- `--fuzzy` reads beyond the end of the shorter word and gets wrong distances for words of different length.
- Cache method `eix::...` with a nonexistent overlay crashes.
- An empty `EAPI_REGEX` prints a warning for every file which is no ebuild.

Text which is not valid UTF-8 is printed with replacement characters.
There is no message with debugging hints after a segmentation fault.

## License

GNU General Public License v3 or later, see `LICENSE`. See `AUTHORS` for the authors of the original eix.
