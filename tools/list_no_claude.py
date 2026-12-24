#!/usr/bin/env python3
"""列出启用账号里模型列表没有 Claude 的账号及其分组（只读）。

在 rs2 服务器上:  python3 -I tools/list_no_claude.py
在本机:          ssh root@rs2.4code.us \
                   'cd /home/wangzhong/workspace/kiro.rs && python3 -I - ' < tools/list_no_claude.py

服务端已记录模型状态时直接使用；没有记录时实时查询上游。--live 强制实时查询。

@author wangzhong
"""

import argparse
import json
import sys
import urllib.request
from concurrent.futures import ThreadPoolExecutor


def parse_args():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--config", default="config/config.json", help="读取端口和管理密钥")
    parser.add_argument("--live", action="store_true", help="忽略服务端记录，实时查询")
    return parser.parse_args()


def make_get(config_path):
    with open(config_path, encoding="utf-8") as handle:
        config = json.load(handle)
    base = f"http://127.0.0.1:{config['port']}/api/admin"

    def get(path):
        request = urllib.request.Request(base + path, headers={"x-api-key": config["adminApiKey"]})
        with urllib.request.urlopen(request, timeout=60) as response:
            return json.load(response)

    return get


def claude_count(get, credential, live):
    """返回 Claude 模型数；查询失败返回 None。"""
    if not live and credential.get("claudeModelCount") is not None:
        return credential["claudeModelCount"]
    try:
        models = get(f"/credentials/{credential['id']}/models")["models"]
    except Exception:  # 单个账号失败不影响其它账号
        return None
    return sum("claude" in model["modelId"].lower() for model in models)


def show(title, rows):
    print(f"\n== {title}（{len(rows)} 个账号）")
    for row in rows:
        groups = ",".join(row.get("groups") or []) or "无分组"
        print(f"#{row['id']}\t{row.get('subscriptionTitle') or '-'}\t{groups}")


def main():
    args = parse_args()
    get = make_get(args.config)
    enabled = [c for c in get("/credentials")["credentials"] if not c["disabled"]]
    with ThreadPoolExecutor(max_workers=3) as pool:
        counts = list(pool.map(lambda c: claude_count(get, c, args.live), enabled))
    paired = sorted(zip(enabled, counts), key=lambda item: item[0]["id"])
    print(f"启用账号 {len(enabled)} 个")
    show("没有 Claude", [c for c, n in paired if n == 0])
    show("查询失败，状态未知", [c for c, n in paired if n is None])


if __name__ == "__main__":
    sys.exit(main())
