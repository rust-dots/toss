import { useLayoutEffect, useRef, useState, type FormEvent } from "react";
import { createPortal } from "react-dom";
import type { AccountSummaryView, TossConnectionIssue, TossSessionCredentials } from "../api/types";
import { isPositiveAccountSeq, normalizeTossConnectionIssue, TOSS_CONNECTION_GUIDANCE } from "../api/client";
import { ACCOUNT_STATUS_LABEL, needsKeySetup } from "./AccountSummaryStrip";

interface TossConnectModalProps {
  account: AccountSummaryView;
  canConfigureInApp: boolean;
  accountBusy?: boolean;
  onCheck: () => Promise<AccountSummaryView>;
  onConnectSession: (credentials: TossSessionCredentials) => Promise<AccountSummaryView>;
  onClose: () => void;
}

export function TossConnectModal({ account, canConfigureInApp, accountBusy, onCheck, onConnectSession, onClose }: TossConnectModalProps): JSX.Element {
  const panel = useRef<HTMLDialogElement>(null);
  const form = useRef<HTMLFormElement>(null);
  const firstButton = useRef<HTMLButtonElement>(null);
  const inFlight = useRef(false);
  const mounted = useRef(false);
  const [replacing, setReplacing] = useState(false);
  const [working, setBusy] = useState(false);
  const [result, setResult] = useState("");
  const [resultIssue, setResultIssue] = useState<TossConnectionIssue>();
  const busy = working || accountBusy;
  const issue = resultIssue ?? account.connectionIssue;

  function reportAccount(response: AccountSummaryView): void {
    setResultIssue(response.connectionIssue);
    setResult(response.connectionIssue ? "" : `확인 결과 · ${ACCOUNT_STATUS_LABEL[response.status]}`);
  }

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
    if (inFlight.current || busy || account.status === "offline") return;
    inFlight.current = true;
    setBusy(true);
    setResult("");
    setResultIssue(undefined);
    try {
      const response = await onCheck();
      if (mounted.current) reportAccount(response);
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
    if (accountSeq && !isPositiveAccountSeq(accountSeq)) {
      setResult("올바른 계좌 식별 번호를 입력하세요.");
      return;
    }
    inFlight.current = true;
    setBusy(true);
    setResult("");
    setResultIssue(undefined);
    try {
      const response = await onConnectSession({
        client_id: String(fields.get("client_id") ?? "").trim(),
        client_secret: String(fields.get("client_secret") ?? "").trim(),
        ...(accountSeq ? { account_seq: accountSeq } : {}),
      });
      if (!mounted.current) return;
      if (response.status === "connected") close();
      else { setReplacing(false); reportAccount(response); }
    } catch (error) {
      if (mounted.current) setResultIssue(normalizeTossConnectionIssue(error) ?? "credential_connect_failed");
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
      <p>토스 OpenAPI · {issue ? TOSS_CONNECTION_GUIDANCE[issue].label : ACCOUNT_STATUS_LABEL[account.status]}</p>
      {account.keysConfigured && <p data-testid="toss-keys-saved-banner">로컬 .env 라이브 API 키 자동연동됨</p>}
      {account.missingNames?.length ? <p className="toss-env-names">필요한 설정 · {account.missingNames.join(", ")}</p> : null}
      <button ref={firstButton} type="button" data-testid="toss-connect-verify" aria-disabled={busy || account.status === "offline"} onClick={() => void verify()}>
        {busy ? "확인 중…" : "연결 재확인"}
      </button>
      {canConfigureInApp && !needsKeySetup(account) && <button type="button" data-testid="toss-replace-keys-toggle"
        disabled={busy} aria-controls="toss-key-form" aria-expanded={replacing} onClick={() => setReplacing(!replacing)}>
        다른 API 키로 교체</button>}
      {canConfigureInApp && (needsKeySetup(account) || replacing) ? (
        <form id="toss-key-form" ref={form} onSubmit={(event) => void connect(event)} autoComplete="off">
          <label>Client ID <input name="client_id" autoComplete="off" spellCheck={false} required disabled={busy} /></label>
          <label>Client Secret <input name="client_secret" type="password" autoComplete="off" required disabled={busy} /></label>
          <div className="toss-account-field">
            <label htmlFor="toss-account-seq">계좌 식별 번호</label>
            <input id="toss-account-seq" name="account_seq" inputMode="numeric" autoComplete="off"
              aria-describedby="toss-account-seq-help" disabled={busy} />
            <small id="toss-account-seq-help">계좌 식별 번호 (비워두면 /api/v1/accounts로 자동 조회)</small>
          </div>
          <button type="submit" data-testid="toss-connect-submit" disabled={busy}>연결 설정 저장</button>
        </form>
      ) : !canConfigureInApp && !account.keysConfigured && <p>로컬 .env에 TOSS_CLIENT_ID, TOSS_CLIENT_SECRET, TOSS_ACCOUNT_SEQ를 설정하고 서비스를 재시작하세요.</p>}
      <p role="status" data-testid="toss-connect-result" data-connection-issue={result ? undefined : issue}>
        {result || (issue && TOSS_CONNECTION_GUIDANCE[issue].detail)}
      </p>
    </dialog>,
    document.body,
  );
}
