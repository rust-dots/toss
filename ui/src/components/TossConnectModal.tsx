import { useLayoutEffect, useRef, useState, type FormEvent } from "react";
import { createPortal } from "react-dom";
import type { AccountStatus, AccountSummaryView, TossSessionCredentials } from "../api/types";
import { ACCOUNT_STATUS_LABEL } from "./AccountSummaryStrip";

const CONNECTION_ERROR: Record<string, string> = {
  service_restart_required: "로컬 .env를 설정한 뒤 서비스를 재시작하고 연결 상태를 확인하세요.",
  toss_auth_failed: "토스 API 인증에 실패했습니다. 키를 확인하세요.",
  toss_ip_not_allowed: "토스 OpenAPI의 허용 IP를 확인하세요.",
  toss_account_not_found: "토스 계좌 식별 번호를 확인하세요.",
};

interface TossConnectModalProps {
  status: AccountStatus;
  missingNames?: string[];
  canConfigureInApp: boolean;
  onCheck: () => Promise<AccountSummaryView>;
  onConnectSession: (credentials: TossSessionCredentials) => Promise<AccountSummaryView>;
  onClose: () => void;
}

export function TossConnectModal({ status, missingNames, canConfigureInApp, onCheck, onConnectSession, onClose }: TossConnectModalProps): JSX.Element {
  const panel = useRef<HTMLDialogElement>(null);
  const form = useRef<HTMLFormElement>(null);
  const firstButton = useRef<HTMLButtonElement>(null);
  const inFlight = useRef(false);
  const mounted = useRef(false);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState("");

  useLayoutEffect(() => {
    const dialog = panel.current;
    const inputs = form.current;
    const previous = document.activeElement;
    const root = document.getElementById("root");
    const wasInert = root?.hasAttribute("inert");
    mounted.current = true;
    root?.setAttribute("inert", "");
    if (dialog && typeof dialog.showModal === "function") dialog.showModal();
    else dialog?.setAttribute("open", "");
    firstButton.current?.focus();
    return () => {
      mounted.current = false;
      inputs?.reset();
      if (dialog?.open && typeof dialog.close === "function") dialog.close();
      if (!wasInert) root?.removeAttribute("inert");
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus({ preventScroll: true });
    };
  }, []);

  function close(): void {
    form.current?.reset();
    onClose();
  }

  async function verify(): Promise<void> {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    setResult("");
    try {
      const response = await onCheck();
      if (mounted.current) setResult(`토스 OpenAPI · ${ACCOUNT_STATUS_LABEL[response.status]}`);
    } catch {
      if (mounted.current) setResult("토스 연결 상태를 확인하지 못했습니다.");
    } finally {
      inFlight.current = false;
      if (mounted.current) setBusy(false);
    }
  }

  async function connect(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    if (inFlight.current || !canConfigureInApp) return;
    const fields = new FormData(event.currentTarget);
    event.currentTarget.reset();
    const accountSeq = String(fields.get("account_seq") ?? "").trim();
    if (!/^[1-9]\d*$/.test(accountSeq) || !Number.isSafeInteger(Number(accountSeq))) {
      setResult("올바른 계좌 식별 번호를 입력하세요.");
      return;
    }
    inFlight.current = true;
    setBusy(true);
    setResult("");
    try {
      const response = await onConnectSession({
        client_id: String(fields.get("client_id") ?? "").trim(),
        client_secret: String(fields.get("client_secret") ?? "").trim(),
        account_seq: accountSeq,
      });
      if (!mounted.current) return;
      if (response.status === "connected") close();
      else setResult(`연결 결과 · ${ACCOUNT_STATUS_LABEL[response.status]}`);
    } catch (error) {
      const code = error instanceof Error ? error.message : "";
      if (mounted.current) setResult(CONNECTION_ERROR[code] ?? "토스 연결에 실패했습니다. 키와 계좌를 확인하세요.");
    } finally {
      inFlight.current = false;
      if (mounted.current) setBusy(false);
    }
  }

  return createPortal(
    <dialog ref={panel} className="toss-connect-modal" data-testid="toss-connect-modal" aria-labelledby="toss-connect-title"
      aria-modal="true" onCancel={(event) => { event.preventDefault(); close(); }}
      onKeyDown={(event) => {
        if (event.key === "Escape") { event.preventDefault(); close(); }
        if (event.key !== "Tab") return;
        const targets = panel.current?.querySelectorAll<HTMLElement>("button:not(:disabled), input:not(:disabled)");
        if (!targets?.length) return;
        const first = targets[0];
        const last = targets[targets.length - 1];
        const boundary = event.shiftKey ? first : last;
        if (document.activeElement === boundary) {
          event.preventDefault();
          (event.shiftKey ? last : first).focus();
        }
      }}>
      <header>
        <h2 id="toss-connect-title">토스 API 연결 설정</h2>
        <button type="button" data-testid="toss-connect-close" aria-label="연결 설정 닫기" onClick={close}>닫기</button>
      </header>
      <p>토스 OpenAPI · {ACCOUNT_STATUS_LABEL[status]}</p>
      {missingNames?.length ? <p className="toss-env-names">필요한 설정 · {missingNames.join(", ")}</p> : null}
      <button ref={firstButton} type="button" data-testid="toss-connect-verify" disabled={busy} onClick={() => void verify()}>
        {busy ? "확인 중…" : "연결 상태 확인"}
      </button>
      {canConfigureInApp ? (
        <form ref={form} onSubmit={(event) => void connect(event)} autoComplete="off">
          <label>Client ID <input name="client_id" autoComplete="off" spellCheck={false} required disabled={busy} /></label>
          <label>Client Secret <input name="client_secret" type="password" autoComplete="off" required disabled={busy} /></label>
          <label>계좌 식별 번호 <input name="account_seq" inputMode="numeric" autoComplete="off" required disabled={busy} /></label>
          <button type="submit" data-testid="toss-connect-submit" disabled={busy}>이번 실행에 연결</button>
        </form>
      ) : <p>로컬 .env에 TOSS_CLIENT_ID, TOSS_CLIENT_SECRET, TOSS_ACCOUNT_SEQ를 설정하고 서비스를 재시작하세요.</p>}
      <p>토스증권 WTS OpenAPI 설정에서 키, 허용 IP, 계좌 식별 번호를 확인할 수 있습니다.</p>
      <p role="status" data-testid="toss-connect-result">{result}</p>
    </dialog>,
    document.body,
  );
}
