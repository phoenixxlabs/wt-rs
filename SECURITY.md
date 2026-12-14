# Security policy

Send sensitive reports privately to [PhoenixxLabs](mailto:phoenixx@phoenixxlabs.com)
with the subject **wt-rs security report**. Include the version, Windows build,
console backend, impact and a small example with invented values.

Keep terminal captures, clipboard contents, settings, session records, logs
and shell history out of public reports. Review profile command lines and
imported settings before use. Report issues against the latest available build
and state whether they also affect earlier versions.

Only **Check for updates** starts an update request. It reads the public
PhoenixxLabs CDN manifest over HTTPS. Only HTTP 404 triggers a single
GitHub Releases lookup. The check sends the application version, without
shell contents or account data. The user confirms before downloading.
Installed copies check the installer length and SHA-256 against the release
metadata before running Setup. Portable copies open a browser. During a
live switch, terminal state travels through inherited local pipes.
Azure Cloud Shell is a separate, optional network feature.
