import type { AccountStatus, AccountSummaryView } from "../api/types";
import { TOSS_CONNECTION_GUIDANCE } from "../api/client";

export const ACCOUNT_STATUS_LABEL: Record<AccountStatus, string> = {
  unconfigured: "미연결",
  checking: "확인 중",
  connected: "연결됨",
  limited: "연결 제한",
  offline: "오프라인",
  error: "조회 실패",
};

function krw(value: string | null, signed = false): string {
  if (value === null) return "—";
  const [integer, fraction] = value.split(".");
  const whole = BigInt(integer);
  const suffix = fraction?.replace(/0+$/, "");
  const sign = whole === 0n && suffix && value.startsWith("-") ? "-" : signed && Number(value) > 0 ? "+" : "";
  return `${sign}${whole.toLocaleString("ko-KR")}${suffix ? `.${suffix}` : ""}원`;
}

function compactKrw(value: string | null, signed = false): string {
  if (!value || !Number.isFinite(Number(value)) || Math.abs(Number(value)) < 1_000_000) return krw(value, signed);
  return new Intl.NumberFormat("ko-KR", { notation: "compact", maximumFractionDigits: 2,
    signDisplay: signed ? "exceptZero" : "auto" }).format(Number(value)) + "원";
}

export function needsKeySetup(model: AccountSummaryView): boolean {
  return model.keysConfigured === false || (model.keysConfigured === undefined &&
    !!model.missingNames?.some((name) => name === "TOSS_CLIENT_ID" || name === "TOSS_CLIENT_SECRET"));
}

function tone(value: string | null): string {
  return Number(value) > 0 ? "signal-good" : Number(value) < 0 ? "signal-risk" : "";
}

export function AccountSummaryStrip({ model, onOpenConnect, onRecheck, busy }: {
  model: AccountSummaryView;
  onOpenConnect: () => void;
  onRecheck?: () => void;
  busy?: boolean;
}): JSX.Element {
  const rate = model.returnPct === null ? null : Number(model.returnPct);
  const rateText = rate === null ? "—" : `${rate > 0 ? "+" : ""}${rate.toFixed(2)}%`;
  const scope = model.currencyScope === "KRW_POSITIONS" ? "국내 주식·비용 전"
    : model.currencyScope === "KRW_CONVERTED_POSITIONS" ? "원화 환산" : null;
  const guidance = model.connectionIssue && TOSS_CONNECTION_GUIDANCE[model.connectionIssue];
  return (
    <section className="account-summary-strip" aria-label="토스 계좌 요약" data-testid="account-summary-strip" data-flow-mask="text">
      <div className="account-metric">
        <span>예수금 (잔액)</span>
        <strong data-testid="account-cash-balance" title={model.cashBalanceKrw === null
          ? model.cashUnavailableReason ?? (model.status === "connected" ? "예수금 조회 미지원" : model.unavailableReason) : krw(model.cashBalanceKrw)}>
          {compactKrw(model.cashBalanceKrw)}
        </strong>
        {model.cashBalanceKrw === null && model.status === "connected" && <small>예수금 조회 미지원</small>}
      </div>
      <div className="account-metric">
        <span title={scope ?? undefined}>총평가금액</span>
        <strong data-testid="account-total-valuation" title={[krw(model.totalValuationKrw), scope].filter(Boolean).join(" · ")}>{compactKrw(model.totalValuationKrw)}</strong>
      </div>
      <div className="account-metric">
        <span>평가손익 · 수익률</span>
        <div className="account-pnl">
          <strong data-testid="account-unrealized-pnl" className={tone(model.unrealizedPnlKrw)} title={krw(model.unrealizedPnlKrw, true)}>{compactKrw(model.unrealizedPnlKrw, true)}</strong>
          <strong data-testid="account-return-pct" className={tone(model.returnPct)}>{rateText}</strong>
        </div>
      </div>
      <div className="account-connection">
        <span data-testid="toss-connection-status" data-status={model.status} aria-live="polite"
          data-connection-issue={model.connectionIssue}
          title={[guidance?.detail ?? model.unavailableReason, model.asOf].filter(Boolean).join(" · ")}>
          토스 OpenAPI · {guidance?.label ?? ACCOUNT_STATUS_LABEL[model.status]}
          {model.asOf && (model.status === "error" || model.status === "limited") &&
            (model.cashBalanceKrw !== null || model.totalValuationKrw !== null) ? " · 지연" : ""}
        </span>
        <button type="button" className="tb-btn" data-testid="toss-connect-settings" disabled={busy} onClick={() => {
          onOpenConnect();
          if (model.status !== "offline" && !needsKeySetup(model)) onRecheck?.();
        }}>{model.connectionIssue === "toss_ip_not_allowed" ? "허용 IP 상태" : needsKeySetup(model) ? "토스 API 연결 설정"
          : model.keysConfigured ? "연결 재확인" : "연결 상태 확인"}</button>
      </div>
    </section>
  );
}
