# Copyright 2026 the Runebender Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Request one edit from the explicitly selected model for the ignored Rust evaluation."""

import json
import os
import sys
from urllib.request import Request, urlopen


def main():
    provider = os.environ["RUNEBENDER_EVAL_PROVIDER"]
    model = os.environ["RUNEBENDER_EVAL_MODEL"]
    headers = {"Content-Type": "application/json"}
    if provider == "gemini":
        endpoint = "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
        headers["Authorization"] = "Bearer " + os.environ["GEMINI_API_KEY"]
    elif provider == "local":
        port = int(os.environ.get("RUNEBENDER_EVAL_PORT", "8080"))
        endpoint = f"http://127.0.0.1:{port}/v1/chat/completions"
    else:
        raise ValueError("Select gemini or local for RUNEBENDER_EVAL_PROVIDER")

    task = json.load(sys.stdin)
    messages = [
        {
            "role": "system",
            "content": "You are editing one synthetic glyph. Return a JSON object with "
            "one operations array conforming to operation_schema. Use supplied object IDs.",
        },
        {"role": "user", "content": json.dumps(task, separators=(",", ":"))},
    ]
    body = {"model": model, "messages": messages, "temperature": 0,
            "response_format": {"type": "json_object"}}
    request = Request(endpoint, headers=headers, data=json.dumps(body).encode())
    with urlopen(request, timeout=120) as response:
        output = json.load(response)
    operations = json.loads(output["choices"][0]["message"]["content"])["operations"]
    if not isinstance(operations, list):
        raise ValueError("The model must return an operations array")
    json.dump(operations, sys.stdout)


if __name__ == "__main__":
    main()
