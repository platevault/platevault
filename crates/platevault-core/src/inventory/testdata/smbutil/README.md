# smbutil statshares fixtures

Golden output of `smbutil statshares`, byte for byte as macOS prints it, with
its field padding. The trailing-whitespace hook skips this folder so the
padding stays.

Layout, from Apple's SMBClient source at
[99da2d9a](https://github.com/apple-oss-distributions/SMBClient/blob/99da2d9a4bbe17cde3cee382ad3edc16e25f5535/smbutil/statshares.c):

- `print_header` (L116-126): a blank line, 98 `=`, the column titles
  `%-30s%-30s%s`, 98 `=`.
- `interpret_and_display` (L169-): the share name `%-30s`, then each attribute
  `%-30s%-30s%s` after an empty first field. `FILE_IDS_SUPPORTED TRUE` is
  printed only when the server reports file IDs (L420-422).
- `print_delimiter` (L160-167) between shares of `-a`, and `print_footer`
  (L128-135) last: a blank line, 98 `-`.
- The share name is the mount's, decoded once (`get_share_name`, L75-104;
  called at L924).

The attributes of `test-share` are a real capture from macOS 10.13.2,
posted at <https://lists.samba.org/archive/samba/2017-November/212000.html>
(the mail wrapped its `SMB_NEGOTIATE` lines and dropped the share padding).

| File | Shows |
| --- | --- |
| `statshares-m-footer.txt` | `-m` with Apple's footer, one share (L1059-1061) |
| `statshares-a-two-shares.txt` | `-a` with two shares and the delimiter (L980-1003) |
| `statshares-m-space.txt` | a share name with a space |
| `statshares-m-percent.txt` | a share literally named `Flats%25`, no file IDs |
