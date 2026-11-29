#!/bin/sh
# Pull the server runner's tables and log into the local demos directory (no deletes, files are keyed by panda id).
K=D:/Backup_C/Config_Dotfiles/.ssh
A=${1:-D:/Projects/KallBet/target/research-archive-ext/derived/demos}
SSH="-i $K/studyflow -o UserKnownHostsFile=$K/known_hosts"
scp $SSH -q 'root@45.141.36.7:/root/kb-demos/out/rounds/*' "$A/rounds/" || exit 1
scp $SSH -q root@45.141.36.7:/root/kb-demos/out/run_log.tsv "$A/run_log_server.tsv"
ls "$A/rounds" | wc -l
