#!/bin/sh
set -eu

project_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
install_bin_dir=${RTASK_INSTALL_DIR:-"$HOME/.local/bin"}

echo "==> 编译 rtask (Release)..."
cd "$project_dir"
cargo build --release --offline 2>/dev/null || cargo build --release

mkdir -p -- "$install_bin_dir" "$project_dir/data"

bin_path="$project_dir/target/release/rtask"
if [ -x "$bin_path" ]; then
    temp_bin=$(mktemp "$install_bin_dir/.rtask.XXXXXX")
    trap 'rm -f -- "$temp_bin"' EXIT HUP INT TERM
    install -m 755 -- "$bin_path" "$temp_bin"
    mv -f -- "$temp_bin" "$install_bin_dir/rtask"
    printf '已安装 rtask: %s/rtask\n' "$install_bin_dir"
fi

printf '\n默认数据库: %s/data/tasks.db\n' "$project_dir"
printf '快速开始:\n'
printf '  • 扫描 erp-1123 任务目录: rtask scan\n'
printf '  • 查看今日统计与总览:     rtask today\n'
printf '  • 启动竖屏 Zellij 看板:   rtask\n'
