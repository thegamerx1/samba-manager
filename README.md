# samba-manager

See every file operation on your Samba shares: who opened, created, renamed or deleted what, from which machine, and when.

![Events page with filters, a timeline of succeeded and failed operations, and a live list of file operations](docs/screenshot.png)

## Features

- Live list of file activity on every share, with user, client machine and IP
- Timeline of activity over time, split into succeeded and failed; drag across it to zoom in
- Filter by share, user, client, operation, result and time range
- Search file paths across the whole history, not just the latest page
- Failed operations (access denied, file not found) stand out from successful ones
- Click any event to see every field and the original log line
- Keeps a year of history by default, with a daily backup
- English, Spanish and Basque

## Getting started

Requirements: a Debian 13 server for Samba, and a machine with Rust, Node 22 and pnpm to build the package.

Build the package:

```sh
make deb
```

Copy it and the installer to the server, then run the installer as root:

```sh
scp dist/samba-manager_0.1.0_amd64.deb deploy/install.sh debian@<server-ip>:
ssh debian@<server-ip>
su -
cd /home/debian && ./install.sh samba-manager_0.1.0_amd64.deb
```

The installer sets up Samba auditing, rsyslog and log rotation, then prints the URL and a generated admin password. Open `http://<server-ip>:8080` and log in. Events show up as soon as someone uses a share.

samba-manager serves plain HTTP. To use HTTPS, put a reverse proxy in front of it, as described in [Operations](docs/OPERATIONS.md#https).

## Why

This project started in 2022. We had a Samba file share on a Debian server and needed auditing to know which user edited or deleted what. Samba's default logging makes it very hard to see what is really going on, and this project fixes that.

## Why not Elasticsearch and Kibana?

Filebeat, Elasticsearch and Kibana can show the same events, and Kibana's dashboards do a lot more. For one file server it's a lot to run: Elasticsearch is a Java service that Elastic's own Kubernetes operator [gives 2 GiB of memory by default](https://www.elastic.co/docs/deploy-manage/deploy/cloud-on-k8s/manage-compute-resources), then add Filebeat, Kibana, and TLS and users for each. Elastic has no Samba integration either, **so you'd still write the log parsing yourself**.

samba-manager is one 10 MB binary that uses about 13 MB of RAM, with SQLite for storage, installed by one script. If you already run an Elastic stack, point Filebeat at `/var/log/samba/audit.log`, the same file this tool reads.

## Limitations

- It shows what Samba's `full_audit` module logs: file and folder operations. Failed logins are not included.
- A share that sets its own `vfs objects` must add `full_audit` to that list, or it is not audited. The installer warns about these shares.

More: [Operations](docs/OPERATIONS.md) · [Development](docs/DEVELOPMENT.md)

## License

<!-- TODO: license -->
