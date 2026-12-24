/**
 * Nexum 品牌标识。
 * 图形语义：多智能体「节点」经连线汇聚成一个网络核（Nexus = 联结），
 * 用紫→青渐变表现。纯 SVG，跟随主题（渐变固定为品牌色）。
 */
export function LogoMark({ size = 28 }: { size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 48 48"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      aria-label="Nexum"
    >
      <defs>
        <linearGradient id="nx-g" x1="4" y1="4" x2="44" y2="44" gradientUnits="userSpaceOnUse">
          <stop offset="0" stopColor="#8b5cf6" />
          <stop offset="0.55" stopColor="#6366f1" />
          <stop offset="1" stopColor="#22d3ee" />
        </linearGradient>
      </defs>
      {/* 外框六边形 */}
      <path
        d="M24 3.2 41.4 13.6V34.4L24 44.8 6.6 34.4V13.6L24 3.2Z"
        stroke="url(#nx-g)"
        strokeWidth="2.4"
        strokeLinejoin="round"
        opacity="0.85"
      />
      {/* 节点间连线 */}
      <g stroke="url(#nx-g)" strokeWidth="1.8" strokeLinecap="round" opacity="0.9">
        <path d="M24 15.5 15.5 28.5" />
        <path d="M24 15.5 32.5 28.5" />
        <path d="M15.5 28.5H32.5" />
      </g>
      {/* 三个节点 + 中心核 */}
      <circle cx="24" cy="15.5" r="3.1" fill="url(#nx-g)" />
      <circle cx="15.5" cy="28.5" r="3.1" fill="url(#nx-g)" />
      <circle cx="32.5" cy="28.5" r="3.1" fill="url(#nx-g)" />
      <circle cx="24" cy="25.2" r="2.2" fill="url(#nx-g)" opacity="0.65" />
    </svg>
  );
}

export function Logo({ size = 28 }: { size?: number }) {
  return (
    <div className="flex items-center gap-2.5">
      <LogoMark size={size} />
      <div className="leading-none">
        <div className="brand-text text-[17px] font-semibold tracking-tight">Nexum</div>
        <div className="mt-1 text-[10.5px] tracking-wide" style={{ color: "var(--muted)" }}>
          AI AGENT CONTROL
        </div>
      </div>
    </div>
  );
}

/** 平台缩略标记：按平台 id 取易区分的双字母缩写，避免多个 C 撞脸。 */
const PLATFORM_MONOGRAM: Record<string, string> = {
  workbuddy: "W",
  "claude-code": "CL",
  codex: "CX",
  "gemini-cli": "GE",
  cursor: "CU",
};

/** 平台小图标（缩略字母块 + 品牌色，后续可替换为各平台官方图形）。 */
export function PlatformGlyph({
  id,
  name,
  size = 26,
  active = false,
}: {
  id?: string;
  name: string;
  size?: number;
  active?: boolean;
}) {
  const mono = ((id && PLATFORM_MONOGRAM[id]) || name.trim().charAt(0)).toUpperCase();
  const twoChars = mono.length > 1;
  return (
    <div
      className="flex shrink-0 items-center justify-center font-semibold tracking-tight"
      style={{
        width: size,
        height: size,
        fontSize: size * (twoChars ? 0.38 : 0.46),
        borderRadius: size * 0.32,
        background: active ? "var(--brand-grad)" : "var(--panel-2)",
        color: active ? "#fff" : "var(--muted)",
        border: active ? "1px solid transparent" : "1px solid var(--border)",
      }}
      aria-hidden="true"
    >
      {mono}
    </div>
  );
}
