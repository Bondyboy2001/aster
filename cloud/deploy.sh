#!/bin/sh
# Deploy an OCR server on Modal and write Aster's connection file for it:
#   sh cloud/deploy.sh        LightOnOCR-3-4B (modal_ocr.py), ocr.json
#   sh cloud/deploy.sh oxr    OXR-1.0 (modal_oxr.py), oxr.json
#   sh cloud/deploy.sh surya  Surya OCR 2.5 (modal_surya.py), surya.json
#   sh cloud/deploy.sh chandra  Chandra OCR 2 (modal_chandra.py), chandra.json
#   sh cloud/deploy.sh xiaomi  Xiaomi-OCR-0 (modal_xiaomi.py), xiaomi.json
#   sh cloud/deploy.sh unlimited  Unlimited-OCR-2 (modal_unlimited.py), unlimited.json
#   sh cloud/deploy.sh paddle     PaddleOCR-VL-1.8 (modal_paddle.py), paddle.json
#   sh cloud/deploy.sh ocria      OCRia-nano 1.5.2 (modal_ocria.py), ocria.json
#   sh cloud/deploy.sh indra      Indra OCR 1.2.0 (modal_indra.py), indra.json
# All use the one key in the `orchid-ocr` Secret. Safe to run again: the API
# key is kept unless it has been lost.
set -eu

HERE=$(cd "$(dirname "$0")" && pwd)
# The Modal names keep the app's old name (Orchid OCR): they are deployed, and
# renaming them means redeploying every engine and downloading the weights again.
SECRET="orchid-ocr"
VOLUME="orchid-ocr-weights"
CONF_DIR="$HOME/Library/Application Support/aster"
# The LightOnOCR connection, which holds the key.
KEY_CONF="$CONF_DIR/ocr.json"
DOWNLOAD=1
case "${1:-lighton}" in
  lighton) MODEL="lightonai/LightOnOCR-3-4B"; APP="$HERE/modal_ocr.py"; CONF="$KEY_CONF" ;;
  oxr) MODEL="SoMarkAI/OXR-1.0"; APP="$HERE/modal_oxr.py"; CONF="$CONF_DIR/oxr.json" ;;
  surya) MODEL="datalab-to/surya-ocr-2.5"; APP="$HERE/modal_surya.py"; CONF="$CONF_DIR/surya.json" ;;
  chandra) MODEL="datalab-to/chandra-ocr-2"; APP="$HERE/modal_chandra.py"; CONF="$CONF_DIR/chandra.json" ;;
  xiaomi) MODEL="xiaomi-research/Xiaomi-OCR-0"; APP="$HERE/modal_xiaomi.py"; CONF="$CONF_DIR/xiaomi.json" ;;
  unlimited) MODEL="baidu/Unlimited-OCR-2"; APP="$HERE/modal_unlimited.py"; CONF="$CONF_DIR/unlimited.json" ;;
  paddle) MODEL="PaddlePaddle/PaddleOCR-VL-1.8"; APP="$HERE/modal_paddle.py"; CONF="$CONF_DIR/paddle.json" ;;
  ocria) MODEL="llamaindex/OCRia-nano"; APP="$HERE/modal_ocria.py"; CONF="$CONF_DIR/ocria.json"; DOWNLOAD=0 ;;
  glm) MODEL="zai-org/GLM-OCR"; APP="$HERE/modal_glm.py"; CONF="$CONF_DIR/glm.json" ;;
  nanonets) MODEL="nanonets/Nanonets-OCR-s"; APP="$HERE/modal_nanonets.py"; CONF="$CONF_DIR/nanonets.json" ;;
  indra) MODEL="datalab-to/indra-ocr"; APP="$HERE/modal_indra.py"; CONF="$CONF_DIR/indra.json"; DOWNLOAD=0 ;;
  *) echo "usage: sh cloud/deploy.sh [lighton|oxr|surya|chandra|xiaomi|unlimited|paddle|ocria|indra|glm|nanonets]" >&2; exit 2 ;;
esac
# Orchid's own connection file, where the key lived before Aster.
OLD_CONF="$HOME/Library/Application Support/dev.orchid.app/ocr.json"

if command -v modal >/dev/null 2>&1; then
  MODAL=modal
elif [ -x "$HOME/.local/bin/modal" ]; then
  MODAL="$HOME/.local/bin/modal"
else
  echo "modal CLI not found. Install it (uv tool install modal) and run: modal setup" >&2
  exit 1
fi

umask 077
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT; trap 'exit 130' INT; trap 'exit 143' TERM

# Check Modal auth/secrets and pinned model weights in parallel to avoid sequential CLI startups.
# Repeat deploys with a cached verified stamp skip both cold Modal CLI checks unless MODAL_VERIFY=1 or ROTATE_KEY=1.
REV=$(sed -n 's/^MODEL_REVISION = "\(.*\)"$/\1/p' "$APP")
VOL_SUB=orchid-done
CACHE_DIR="$HOME/.cache/aster-modal-ready"
STAMP_KEY=$(printf '%s|%s|%s' "$SECRET" "$MODEL" "$REV" | shasum -a 256 | awk '{print $1}')
STAMP_FILE="$CACHE_DIR/$STAMP_KEY"
CACHED_READY=0
if [ "${MODAL_VERIFY:-0}" != 1 ] && [ "${ROTATE_KEY:-}" != 1 ] && [ -n "$REV" ] && [ -f "$STAMP_FILE" ]; then
  CACHED_READY=1
fi
if [ -z "$REV" ] && [ "$DOWNLOAD" = 1 ]; then
  # Unpinned models follow the latest revision: resolve it here so the Volume can be checked without
  # starting a Modal container (a `modal run` costs ~10s even when nothing needs downloading).
  REV=$(curl -fsSL --max-time 8 "https://huggingface.co/api/models/$MODEL" 2>/dev/null |
    python3 -c 'import json, sys; print(json.load(sys.stdin).get("sha", ""))' 2>/dev/null || true)
  VOL_SUB="hub/models--$(printf '%s' "$MODEL" | sed 's#/#--#g')/snapshots"
fi
SEC_PID=""
VOL_PID=""
if [ "$CACHED_READY" = 0 ]; then
  "$MODAL" secret list --json >"$TMP/secrets.json" 2>"$TMP/secrets.err" &
  SEC_PID=$!
  if [ -n "$REV" ] && [ "$DOWNLOAD" = 1 ]; then
    "$MODAL" volume ls "$VOLUME" "$VOL_SUB" >"$TMP/vol.txt" 2>/dev/null &
    VOL_PID=$!
  fi
fi

# Compile while the independent Modal checks are in flight, ahead of other builds queued on this Mac.
export CARGO_URGENT=1
sh "$HERE/build-proxy.sh"

# --- API key -------------------------------------------------------------
# Modal never shows a Secret's value again, so the local file is the only copy.
KEY=""
for f in "$KEY_CONF" "$CONF" "$OLD_CONF"; do
  if [ -z "$KEY" ] && [ -f "$f" ]; then
    KEY=$(plutil -extract key raw -o - "$f" 2>/dev/null || true)
  fi
done

if [ "$CACHED_READY" = 1 ] && [ -n "$KEY" ]; then
  echo "Using cached Modal secret & weights verification (set MODAL_VERIFY=1 to re-check)."
else
  if [ -z "$SEC_PID" ]; then
    "$MODAL" secret list --json >"$TMP/secrets.json" 2>"$TMP/secrets.err"
  elif ! wait "$SEC_PID"; then
    if ! "$MODAL" profile current >/dev/null 2>&1; then
      echo "Not logged in to Modal. Run: modal setup" >&2
    else
      cat "$TMP/secrets.err" >&2
    fi
    exit 1
  fi

  if grep -q "\"$SECRET\"" "$TMP/secrets.json"; then
    if [ -z "$KEY" ]; then
      if [ "${ROTATE_KEY:-}" != 1 ]; then
        echo "Secret $SECRET exists but $CONF has no key. Run with ROTATE_KEY=1 to replace the key." >&2
        exit 1
      fi
      echo "ROTATE_KEY=1: replacing the key in Secret $SECRET."
      KEY=$(openssl rand -hex 32)
      printf '{"ORCHID_OCR_KEY":"%s"}\n' "$KEY" >"$TMP/key.json"
      "$MODAL" secret create "$SECRET" --from-json "$TMP/key.json" --force >/dev/null
    else
      echo "Using the existing key."
    fi
  else
    echo "Creating Secret $SECRET."
    [ -n "$KEY" ] || KEY=$(openssl rand -hex 32)
    printf '{"ORCHID_OCR_KEY":"%s"}\n' "$KEY" >"$TMP/key.json"
    "$MODAL" secret create "$SECRET" --from-json "$TMP/key.json" >/dev/null
  fi

  # --- Weights (CPU container) ---------------------------------------------------
  # A pinned model's `download` leaves `orchid-done/<revision>` once its weights are all in the Volume;
  # unpinned models are checked against the latest HuggingFace snapshot directory. With either there,
  # the download step is skipped.
  if [ "$DOWNLOAD" = 0 ]; then
    echo "Model weights are installed in the CPU image."
  elif [ -n "$VOL_PID" ] && wait "$VOL_PID" && [ -n "$REV" ] && grep -qF "$REV" "$TMP/vol.txt"; then
    echo "Weights already in the Volume."
  else
    echo "Fetching weights into the Volume."
    "$MODAL" run "$APP::download"
  fi
  if [ -n "$REV" ]; then
    mkdir -p "$CACHE_DIR"
    : >"$STAMP_FILE"
  fi
fi

# --- Deploy ----------------------------------------------------------------
echo "Deploying."
{ "$MODAL" deploy "$APP" 2>&1; echo $? >"$TMP/rc"; } | tee "$TMP/deploy.log"
if [ "$(cat "$TMP/rc")" != 0 ]; then
  echo "modal deploy failed." >&2
  exit 1
fi
URL=$(grep -Eo 'https://[A-Za-z0-9.-]+\.modal\.run' "$TMP/deploy.log" | tail -n 1 || true)
# A class's endpoint (Surya's, `modal_surya.py`) is printed only when it is
# first made; ask Modal for it then, with the Python the modal CLI runs on.
CLS=$(sed -n 's/^class \([A-Za-z_]*\):$/\1/p' "$APP" | head -n 1)
if [ -z "$URL" ] && [ -n "$CLS" ]; then
  APP_NAME=$(sed -n 's/^app = modal.App("\(.*\)")$/\1/p' "$APP")
  PY=$(sed -n '1s/^#!//p' "$(command -v "$MODAL")")
  URL=$("$PY" -c "import modal; print(modal.Cls.from_name('$APP_NAME', '$CLS')().serve.get_web_url())" 2>/dev/null || true)
fi
if [ -z "$URL" ]; then
  echo "Could not find the endpoint URL in the deploy output." >&2
  exit 1
fi

# --- Connection file ---------------------------------------------------------
mkdir -p "$CONF_DIR"
printf '{"url":"%s","key":"%s"}\n' "$URL" "$KEY" >"$TMP/ocr.json"
chmod 600 "$TMP/ocr.json"
mv "$TMP/ocr.json" "$CONF"
chmod 600 "$CONF"

echo "Deployed $MODEL: $URL"
echo "Wrote $CONF"
