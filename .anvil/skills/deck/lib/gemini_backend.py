"""Zero-dependency Gemini image generation backend for ``deck-imagegen``.

Implements the ``deck-imagegen-adapter`` contract
(``commands/deck-imagegen-adapter.md``):

    class GeminiBackend:
        def generate(self, prompt: str, style: str, steps: int | None) -> bytes: ...

Uses only Python stdlib (``urllib.request``, ``json``, ``base64``, ``os``) —
no new pip dependencies, preserving the pydantic+pyyaml-only base contract.

Authentication reads ``GEMINI_API_KEY`` or ``GOOGLE_API_KEY`` from the
environment and passes it via the ``x-goog-api-key`` HTTP header (never in
the URL or exception messages).

Supports both Gemini native image generation models (``:generateContent``,
default ``gemini-2.5-flash-image``) and Imagen models (``imagen-*:predict``).
Override the model via ``GeminiBackend(model=...)`` or the
``ANVIL_GEMINI_IMAGE_MODEL`` environment variable.
"""

from __future__ import annotations

import base64
import binascii
import json
import os
import urllib.error
import urllib.parse
import urllib.request

__all__ = (
    "BackendError",
    "DEFAULT_MODEL",
    "DEFAULT_TIMEOUT_S",
    "GeminiBackend",
    "generate",
)

DEFAULT_MODEL: str = "gemini-2.5-flash-image"
DEFAULT_TIMEOUT_S: float = 120.0
_API_BASE: str = "https://generativelanguage.googleapis.com/v1beta/models"


class BackendError(Exception):
    """Raised when the Gemini image backend cannot produce valid image bytes.

    Locally defined (not imported from ``imagegen``) per the adapter contract's
    MRO-name decoupling rule.
    """


class GeminiBackend:
    """Zero-dependency stdlib Gemini/Imagen adapter for ``deck-imagegen``.

    Register in ``.anvil/config.json`` as::

        {
          "version": 1,
          "deck": {
            "imagegen": {
              "backend": "anvil.skills.deck.lib.gemini_backend:GeminiBackend",
              "default_policy": "generative-eligible"
            }
          }
        }
    """

    def __init__(
        self,
        model: str | None = None,
        api_key: str | None = None,
        timeout: float = DEFAULT_TIMEOUT_S,
    ) -> None:
        self.model = (
            model
            or os.environ.get("ANVIL_GEMINI_IMAGE_MODEL")
            or DEFAULT_MODEL
        )
        self._api_key = api_key
        self.timeout = float(timeout)

    def generate(self, prompt: str, style: str, steps: int | None) -> bytes:
        """Generate PNG/JPEG/WebP image bytes from ``prompt`` via Gemini API.

        Raises
        ------
        BackendError
            When no API key is configured, the HTTP request fails/times out,
            or the response does not contain valid base64 image bytes.
        """
        api_key = (
            self._api_key
            or os.environ.get("GEMINI_API_KEY")
            or os.environ.get("GOOGLE_API_KEY")
        )
        if not api_key:
            raise BackendError(
                "Gemini image backend requires GEMINI_API_KEY or GOOGLE_API_KEY "
                "in the environment."
            )

        encoded_model = urllib.parse.quote(self.model, safe="")
        is_imagen = self.model.lower().startswith("imagen-")
        if is_imagen:
            url = f"{_API_BASE}/{encoded_model}:predict"
            payload: dict = {
                "instances": [{"prompt": prompt}],
                "parameters": {"sampleCount": 1},
            }
        else:
            url = f"{_API_BASE}/{encoded_model}:generateContent"
            payload = {
                "contents": [{"parts": [{"text": prompt}]}],
                "generationConfig": {"responseModalities": ["IMAGE"]},
            }

        req = urllib.request.Request(
            url,
            data=json.dumps(payload).encode("utf-8"),
            headers={
                "Content-Type": "application/json",
                "x-goog-api-key": api_key,
            },
            method="POST",
        )
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                resp_data = json.loads(resp.read().decode("utf-8"))
        except urllib.error.HTTPError as exc:
            detail = ""
            try:
                detail = exc.read().decode("utf-8", errors="replace")[:300]
            except OSError:
                pass
            raise BackendError(
                f"Gemini image API HTTP {exc.code}: {detail or exc.reason}"
            ) from exc
        except (
            urllib.error.URLError,
            TimeoutError,
            OSError,
            json.JSONDecodeError,
        ) as exc:
            raise BackendError(f"Gemini image API request failed: {exc}") from exc

        b64_data = (
            _extract_imagen_b64(resp_data)
            if is_imagen
            else _extract_generate_content_b64(resp_data)
        )
        try:
            return base64.b64decode(b64_data, validate=True)
        except (binascii.Error, ValueError) as exc:
            raise BackendError(
                f"Gemini image API returned invalid base64 image data: {exc}"
            ) from exc


def _extract_generate_content_b64(resp_data: dict) -> str:
    candidates = resp_data.get("candidates") or []
    for cand in candidates:
        parts = cand.get("content", {}).get("parts") or []
        for part in parts:
            if not isinstance(part, dict):
                continue
            inline = part.get("inlineData") or part.get("inline_data")
            if isinstance(inline, dict) and isinstance(inline.get("data"), str):
                return inline["data"]
    raise BackendError(
        f"Gemini generateContent response contained no image inlineData: {resp_data!r}"
    )


def _extract_imagen_b64(resp_data: dict) -> str:
    predictions = resp_data.get("predictions") or []
    for pred in predictions:
        if isinstance(pred, dict) and isinstance(
            pred.get("bytesBase64Encoded"), str
        ):
            return pred["bytesBase64Encoded"]
    raise BackendError(
        f"Gemini Imagen predict response contained no bytesBase64Encoded: {resp_data!r}"
    )


def generate(prompt: str, style: str, steps: int | None) -> bytes:
    """Module-level callable entrypoint matching the ``deck-imagegen`` contract."""
    return GeminiBackend().generate(prompt, style, steps)
