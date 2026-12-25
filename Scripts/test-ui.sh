#!/bin/bash
# 界面回归的汇总入口。Scripts/RegressionTests 的每一套各有一个 test-*.sh 启动脚本，这里是唯一的一份清单，
# 按对桌面的影响分成两组：
#   静默（quiet）：不建窗口，或者窗口放在屏幕外、App 不会成为前台。本机可以在后台跑，不打扰正在用电脑的人。
#   前台（foreground）：会弹出可见窗口或抢走键盘焦点。由 CI 的 ui-regression job 运行，本机只在主动想看时运行。
# 一套失败不会中断其余的套。结束时列出各套的结果，有失败时退出码为 1，清单里标明的已知失败除外。
#
# 用法：Scripts/test-ui.sh [--all | --foreground | --only 名称[,名称…]] [--summary 文件] [--logs 目录] [--list]
#   不带参数        只跑静默集
#   --all           静默集加前台集（CI 用）
#   --foreground    只跑前台集
#   --only A,B      只跑指定的套，名称见 --list
#   --summary 文件  把结果表以 Markdown 追加到文件（CI 传 ${GITHUB_STEP_SUMMARY}）
#   --logs 目录     每套的完整输出写到这里，默认 .build/ui-regression
#   --list          列出清单后退出
# 环境变量 WDROP_UI_SUITE_TIMEOUT 是单套的时限，单位为秒，默认 900，超时算失败。
#
# 分组按实际运行时屏幕上出现的窗口核对过：FinderServices 会在屏幕中间弹出确认卡片并让它成为 key window，所以归前台。
#
# 不在清单里的三个：test-agent-bridge.sh 和 test-idle-memory-benchmark.sh 要团队签名的构建，后者还是测量工具；
# test-compat-smoke.sh 检查的是兼容性冒烟脚本本身，在兼容性冒烟的工作流里运行。
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"

# 名称|组|启动脚本|前提条件|已知失败
#   前提条件：cli 是装有 claude 和 codex 命令；debug-build 是已用 xcodebuild 构建 Debug。
#   已知失败：「macOS 主版本:日志中的失败信息」。系统版本和失败信息都对上时记为「已知失败」，不影响退出码；
#   其他失败照常算失败。查清并修好后删掉这一栏。
suites() {
    cat <<'EOF'
AgentCLIConfiguration|quiet|test-agent-setup.sh|cli
DiskUsage|quiet|test-disk-usage.sh|
IdleMemoryLifecycle|quiet|test-idle-memory-lifecycle.sh|
ManagementNavigation|quiet|test-management-navigation.sh|
PreviewMemoryBudget|quiet|test-preview-memory-budget.sh|
AnimatedImagePreview|quiet|test-animated-image-preview.sh|
ImageTextSelection|quiet|test-image-text-selection.sh|
ReferenceHealth|quiet|test-reference-health.sh|
SiteIconCache|quiet|test-site-icon-cache.sh|
SearchHighlight|quiet|test-search-highlight.sh|
RichTextPreview|quiet|test-rich-text-preview.sh|
StorageIdleMemory|quiet|test-storage-idle-memory.sh|
CollectionInteraction|quiet|test-collections.sh|
TakeOut|quiet|test-take-out.sh|
ImageDrag|quiet|test-image-drag.sh|
PasteInteraction|foreground|test-paste-interactions.sh|
QuickLookInteraction|foreground|test-quick-look.sh|
DropFilterReveal|foreground|test-drop-filter-reveal.sh|
FileStackInteraction|foreground|test-file-stacks.sh|
SearchInteraction|foreground|test-search-interactions.sh|
LegacyUI|foreground|test-legacy-ui.sh|
TextEntry|foreground|test-text-entry.sh|
SheetFocus|foreground|test-sheet-focus.sh|
HiddenViewLifetime|foreground|test-hidden-view-lifetimes.sh|
AgentApproval|foreground|test-agent-approval.sh|debug-build
FinderServices|foreground|test-finder-services.sh|
EOF
}

usage() {
    sed -n '/^# 用法/,/^# 环境变量/p' "$0" | sed 's/^# \{0,1\}//' >&2
    exit 2
}

group_label() { [[ $1 == quiet ]] && echo "静默" || echo "前台"; }

selection=quiet
only=""
summary_file=""
logs="$repo_root/.build/ui-regression"
while (($# > 0)); do
    case "$1" in
        --all) selection=all ;;
        --foreground) selection=foreground ;;
        --only)
            [[ $# -ge 2 ]] || usage
            selection=only
            only=",$2,"
            shift
            ;;
        --summary)
            [[ $# -ge 2 ]] || usage
            summary_file=$2
            shift
            ;;
        --logs)
            [[ $# -ge 2 ]] || usage
            logs=$2
            shift
            ;;
        --list)
            suites | while IFS='|' read -r name group script requirement _; do
                printf '%-24s %s  Scripts/%s%s\n' "$name" "$(group_label "$group")" "$script" \
                    "${requirement:+  （前提：${requirement}）}"
            done
            exit 0
            ;;
        -h | --help) usage ;;
        *)
            echo "不认识的参数：$1" >&2
            usage
            ;;
    esac
    shift
done

if [[ $selection == only ]]; then
    for name in $(echo "$only" | tr ',' ' '); do
        if ! suites | cut -d'|' -f1 | grep -qx "$name"; then
            echo "清单里没有「${name}」，用 --list 查看全部名称。" >&2
            exit 2
        fi
    done
fi

selected() { # 名称 组
    case "$selection" in
        all) return 0 ;;
        quiet | foreground) [[ $2 == "$selection" ]] ;;
        only) [[ $only == *",$1,"* ]] ;;
    esac
}

missing_requirement() { # 前提条件；满足时不输出
    case "$1" in
        cli)
            local claude="${WDROP_TEST_CLAUDE_BIN:-$(command -v claude || true)}"
            local codex="${WDROP_TEST_CODEX_BIN:-$(command -v codex || true)}"
            [[ -x "$claude" && -x "$codex" ]] || echo "没有找到 claude 和 codex 命令"
            ;;
        debug-build)
            [[ -f "$repo_root/.build/xcode/Build/Products/Debug/Core.o" ]] ||
                echo "先用 xcodebuild 构建 Debug（-derivedDataPath .build/xcode）"
            ;;
    esac
}

is_known_failure() { # 已知失败一栏 日志
    [[ -n $1 && $(sw_vers -productVersion) == "${1%%:*}".* ]] && LC_ALL=C grep -qF -- "${1#*:}" "$2"
}

# 启动脚本放进自己的进程组，超时或按 Ctrl-C 时连同它编译出的测试程序一起结束，不留下开着的窗口。
running_pid=""
stop_running() {
    if [[ -n $running_pid ]]; then
        kill -TERM -- "-$running_pid" 2>/dev/null || true
        sleep 1
        kill -KILL -- "-$running_pid" 2>/dev/null || true
    fi
}
trap 'stop_running; echo; echo "已中断。" >&2; exit 130' INT TERM

timeout_seconds=${WDROP_UI_SUITE_TIMEOUT:-900}
run_suite() { # 启动脚本 日志；返回脚本的退出码，超时返回 124
    set -m
    bash "$repo_root/Scripts/$1" > "$2" 2>&1 &
    running_pid=$!
    set +m
    local waited=0
    while kill -0 "$running_pid" 2>/dev/null; do
        if ((waited >= timeout_seconds)); then
            stop_running
            wait "$running_pid" 2>/dev/null || true
            running_pid=""
            echo "超过 ${timeout_seconds} 秒，已结束。" >> "$2"
            return 124
        fi
        sleep 1
        waited=$((waited + 1))
    done
    local status=0
    wait "$running_pid" || status=$?
    running_pid=""
    return "$status"
}

mkdir -p "$logs"
results=""
passed=0
failed=0
known_failed=0
skipped=0
started_all=$(date +%s)
while IFS='|' read -r name group script requirement known; do
    selected "$name" "$group" || continue
    label=$(group_label "$group")
    log="$logs/${name}.log"
    rm -f "$log"

    reason=$(missing_requirement "$requirement")
    if [[ -n $reason ]]; then
        echo "- ${name}（${label}）跳过：${reason}"
        results+="${name}|${label}|跳过|-|${reason}"$'\n'
        skipped=$((skipped + 1))
        continue
    fi

    echo "▶ ${name}（${label}）"
    started=$(date +%s)
    status=0
    run_suite "$script" "$log" < /dev/null || status=$?
    seconds=$(($(date +%s) - started))
    if ((status == 0)); then
        echo "  ✓ ${seconds} 秒"
        results+="${name}|${label}|通过|${seconds}|"$'\n'
        passed=$((passed + 1))
    elif is_known_failure "$known" "$log"; then
        echo "  ! 已知失败，${seconds} 秒：${known#*:}"
        results+="${name}|${label}|已知失败|${seconds}|${known#*:}"$'\n'
        known_failed=$((known_failed + 1))
    else
        note="退出码 ${status}"
        ((status == 124)) && note="超时"
        echo "  ✗ ${note}，${seconds} 秒。日志：${log}"
        tail -n 15 "$log" | sed 's/^/    /'
        results+="${name}|${label}|失败|${seconds}|${note}"$'\n'
        failed=$((failed + 1))
    fi
done < <(suites)
total_seconds=$(($(date +%s) - started_all))

# 下面的 awk 固定用 LC_ALL=C：macOS 的 awk 按语言环境比较字符串，en_US.UTF-8 下会把不同的中文词判为相等。
echo
echo "通过 ${passed}，失败 ${failed}，已知失败 ${known_failed}，跳过 ${skipped}，共 ${total_seconds} 秒。日志在 ${logs}"
if ((failed > 0)); then
    echo "失败的套："
    printf '%s' "$results" | LC_ALL=C awk -F'|' '$3 == "失败" { print "  " $1 "（" $5 "）" }'
fi

if [[ -n $summary_file ]]; then
    {
        echo "### 界面回归"
        echo
        echo "通过 ${passed}，失败 ${failed}，已知失败 ${known_failed}，跳过 ${skipped}，共 ${total_seconds} 秒。"
        echo
        echo "| 套 | 组 | 结果 | 用时（秒） | 说明 |"
        echo "|---|---|---|---|---|"
        printf '%s' "$results" | LC_ALL=C awk -F'|' '{
            mark = ($3 == "通过") ? "✅ " : ($3 == "失败") ? "❌ " : ($3 == "已知失败") ? "⚠️ " : "⏭️ "
            print "| " $1 " | " $2 " | " mark $3 " | " $4 " | " $5 " |"
        }'
    } >> "$summary_file"
fi

((failed == 0))
