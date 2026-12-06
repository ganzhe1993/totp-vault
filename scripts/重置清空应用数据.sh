#!/usr/bin/env bash
# TOTP Vault 客户端数据重置：清空本机应用保存的全部数据。
#
# 运行即重置，无交互确认：
#   1. 检查应用未在运行；
#   2. 把待清空的目录完整备份到带时间戳的目录，并校验文件数；
#   3. 把原目录移入桌面回收站（gio trash），可恢复；
#   4. 校验原路径确实已不存在。
#
# 用法：
#   ./scripts/重置清空应用数据.sh            # 直接清空
#
# 注意：系统凭据库（Secret Service）中服务 totp-vault/data-key 的旧条目
# 不在本脚本处理范围内；新库使用不同 vault_id，旧条目只是无害残留。

set -euo pipefail

APP_NAME='TOTP Vault'
CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/$APP_NAME"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/$APP_NAME"
LEGACY_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/TotpVault"

if (($# > 0)); then
    if [[ "$1" == '-h' || "$1" == '--help' ]]; then
        printf '用法: %s\n\n运行即清空客户端数据（先备份、再移入回收站）。\n' "$0"
        exit 0
    fi
    printf '未知参数: %s\n' "$1" >&2
    exit 2
fi

# 应用若还在运行，退出时可能把状态写回磁盘，导致清空不彻底。
if pgrep -x totp-vault >/dev/null 2>&1; then
    printf '错误：totp-vault 正在运行，请先关闭应用再执行。\n' >&2
    exit 1
fi

if ! command -v gio >/dev/null 2>&1; then
    printf '错误：找不到 gio，无法把数据移入回收站；为安全起见未做任何改动。\n' >&2
    exit 1
fi

# 每个目标带上类别前缀：config 与 data 的目录基名同为 "TOTP Vault"，
# 只用 basename 会让第二个目标复制进第一个目标的目录里。
targets=()
for spec in "config|$CONFIG_DIR" "data|$DATA_DIR" "legacy|$LEGACY_DIR"; do
    dir="${spec#*|}"
    if [[ -e "$dir" || -L "$dir" ]]; then
        targets+=("$spec")
    fi
done

if ((${#targets[@]} == 0)); then
    printf '没有找到客户端数据，无需清空。\n'
    exit 0
fi

printf '将清空以下客户端数据（保险库、BKV1 备份、PIN、设备密钥、凭据与日志）：\n'
for spec in "${targets[@]}"; do
    printf '  %s/\n' "${spec#*|}"
    find "${spec#*|}" -mindepth 1 -maxdepth 2 -printf '      %p (%s bytes)\n' | sort
done
printf '执行方式：先备份，再把上述目录移入桌面回收站。\n'

backup_root="${XDG_DATA_HOME:-$HOME/.local/share}/TOTP Vault.reset-backup-$(date +%Y%m%d-%H%M%S)"
if ! mkdir -- "$backup_root" 2>/dev/null; then
    printf '错误：备份目录已存在，已中止：%s\n' "$backup_root" >&2
    exit 1
fi
printf '\n备份到: %s\n' "$backup_root"

for spec in "${targets[@]}"; do
    kind="${spec%%|*}"
    dir="${spec#*|}"
    dest="$backup_root/$kind/$(basename "$dir")"
    mkdir -p -- "$(dirname "$dest")"
    cp -a -- "$dir" "$dest"
    # 逐项比对类型、大小与相对路径：文件数相同也可能内容不同。
    if [[ "$(cd "$dir" && find . -printf '%y %s %P\n' | sort)" != \
          "$(cd "$dest" && find . -printf '%y %s %P\n' | sort)" ]]; then
        printf '错误：备份校验失败（%s），已中止；原始数据未改动。\n' "$dir" >&2
        rm -rf -- "$backup_root"
        printf '       本次不完整的备份已删除：%s\n' "$backup_root" >&2
        exit 1
    fi
done
printf '备份校验通过（逐目录结构、文件数与大小一致）。\n'

for spec in "${targets[@]}"; do
    gio trash "${spec#*|}"
done

for spec in "${targets[@]}"; do
    dir="${spec#*|}"
    if [[ -e "$dir" || -L "$dir" ]]; then
        printf '错误：%s 仍存在，请检查回收站操作结果。\n' "$dir" >&2
        exit 1
    fi
done

printf '\n客户端数据已清空。\n'
printf '备份目录: %s\n' "$backup_root"
printf '原数据已移入回收站，可用 gio trash --list 查看、gio trash --restore 还原。\n'
printf '下次启动会按首次运行处理：重新设置 PIN 并创建新保险库。\n'
printf '确认不再需要后，请自行删除备份目录；清空回收站会影响其中其他项目，请谨慎。\n'
