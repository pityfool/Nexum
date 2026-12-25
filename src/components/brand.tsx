import type React from "react";
import workbuddyIcon from "@/assets/platforms/workbuddy.png";
import codebuddyIdeIcon from "@/assets/platforms/codebuddy-ide.png";
import codebuddyCliIcon from "@/assets/platforms/codebuddy-cli.png";
import claudeCodeIcon from "@/assets/platforms/claude-code.svg";
import cursorIcon from "@/assets/platforms/cursor.svg";
import geminiCliIcon from "@/assets/platforms/gemini-cli.svg";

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

/** 平台缩略标记：未收录官方 logo 的平台回退为易区分的双字母缩写，避免多个 C 撞脸。 */
const PLATFORM_MONOGRAM: Record<string, string> = {
  workbuddy: "W",
  "codebuddy-ide": "CB",
  "codebuddy-cli": "CC",
  "vscode-codebuddy": "VS",
  "claude-code": "CL",
  codex: "CX",
  "gemini-cli": "GE",
  cursor: "CU",
};

/** 各接入平台的官方图标（本地资源，与 WorkBuddy 桌面端/官网一致）。 */
const PLATFORM_LOGO: Record<
  string,
  {
    src: string;
    /** 图标四周留白比例（0~0.5）；缺省为满铺裁切 */
    inset?: number;
    /** 满铺时的放大倍数（原图自带透明边距时裁掉） */
    scale?: number;
    /** 满铺时的底板色（缺省透明） */
    bg?: string;
  }
> = {
  workbuddy: { src: workbuddyIcon, scale: 1.18 },
  "codebuddy-ide": { src: codebuddyIdeIcon, scale: 1.22 },
  "codebuddy-cli": { src: codebuddyCliIcon, scale: 1.18, bg: "#09090b" },
  "claude-code": { src: claudeCodeIcon, inset: 0.18 },
  "gemini-cli": { src: geminiCliIcon, inset: 0.16 },
  cursor: { src: cursorIcon },
};

/** VS Code CodeBuddy 扩展官方字形路径（viewBox 2.1 0.63 19.8 22.74，跟随主题着色）。 */
const VSCODE_EXT_GLYPH_PATH =
  "M12.8186 0.927341C12.3127 0.632261 11.6872 0.632262 11.1814 0.927343L2.90588 5.75472C2.40677 6.04588 2.09985 6.58022 2.09985 7.15805V16.8419C2.09985 17.4198 2.40677 17.9541 2.90588 18.2453L11.1814 23.0727C11.6872 23.3677 12.3127 23.3677 12.8186 23.0727L21.0941 18.2453C21.5932 17.9541 21.9002 17.4198 21.9002 16.8419V7.15806C21.9002 6.58022 21.5932 6.04588 21.0941 5.75473L12.8186 0.927341ZM13.7284 15.7031C13.1528 14.8905 13.4369 13.7562 14.3275 13.3109L16.0465 12.4514C17.173 11.8881 17.2579 10.3127 16.1985 9.63167L8.81052 4.88228C8.43485 4.64078 8.00131 5.09426 8.25945 5.4587L10.2699 8.29701C10.8455 9.10954 10.5613 10.2439 9.67074 10.6892L7.95179 11.5487C6.82527 12.1119 6.74036 13.6873 7.79981 14.3684L15.1877 19.1178C15.5634 19.3593 15.997 18.9058 15.7388 18.5414L13.7284 15.7031Z";

/** Codex（OpenAI）官方花结图形路径，viewBox 180×180，跟随主题着色。 */
const CODEX_GLYPH_PATH =
  "M75.91 73.628V62.232c0-.96.36-1.68 1.199-2.16l22.912-13.194c3.119-1.8 6.838-2.639 10.676-2.639 14.394 0 23.511 11.157 23.511 23.032 0 .839 0 1.799-.12 2.758l-23.752-13.914c-1.439-.84-2.879-.84-4.318 0L75.91 73.627Zm53.499 44.383v-27.23c0-1.68-.72-2.88-2.159-3.719L97.142 69.55l9.836-5.638c.839-.48 1.559-.48 2.399 0l22.912 13.195c6.598 3.839 11.035 11.995 11.035 19.912 0 9.116-5.397 17.513-13.915 20.992v.001Zm-60.577-23.99-9.836-5.758c-.84-.48-1.2-1.2-1.2-2.16v-26.39c0-12.834 9.837-22.55 23.152-22.55 5.039 0 9.716 1.679 13.676 4.678L70.993 55.516c-1.44.84-2.16 2.039-2.16 3.719v34.787-.002Zm21.173 12.234L75.91 98.339V81.546l14.095-7.917 14.094 7.917v16.793l-14.094 7.916Zm9.056 36.467c-5.038 0-9.716-1.68-13.675-4.678l23.631-13.676c1.439-.839 2.159-2.038 2.159-3.718V85.863l9.956 5.757c.84.48 1.2 1.2 1.2 2.16v26.389c0 12.835-9.957 22.552-23.27 22.552v.001Zm-28.43-26.75L47.72 102.778c-6.599-3.84-11.036-11.996-11.036-19.913 0-9.236 5.518-17.513 14.034-20.992v27.35c0 1.68.72 2.879 2.16 3.718l29.989 17.393-9.837 5.638c-.84.48-1.56.48-2.399 0Zm-1.318 19.673c-13.555 0-23.512-10.196-23.512-22.792 0-.959.12-1.919.24-2.879l23.63 13.675c1.44.84 2.88.84 4.32 0l30.108-17.392v11.395c0 .96-.361 1.68-1.2 2.16l-22.912 13.194c-3.119 1.8-6.837 2.639-10.675 2.639Zm29.748 14.274c14.515 0 26.63-10.316 29.39-23.991 13.434-3.479 22.071-16.074 22.071-28.91 0-8.396-3.598-16.553-10.076-22.43.6-2.52.96-5.039.96-7.557 0-17.153-13.915-29.99-29.989-29.99-3.239 0-6.358.48-9.477 1.56-5.398-5.278-12.835-8.637-20.992-8.637-14.515 0-26.63 10.316-29.39 23.991-13.434 3.48-22.07 16.074-22.07 28.91 0 8.396 3.598 16.553 10.075 22.431-.6 2.519-.96 5.038-.96 7.556 0 17.154 13.915 29.989 29.99 29.989 3.238 0 6.357-.479 9.476-1.559 5.397 5.278 12.835 8.637 20.992 8.637Z";

/** 平台缩略标记：优先渲染各平台官方 logo；未收录的平台回退为双字母缩写块。 */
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
  const logo = id ? PLATFORM_LOGO[id] : undefined;
  const isCodex = id === "codex";
  const isVscodeExt = id === "vscode-codebuddy";
  const radius = Math.round(size * 0.3);
  const tileStyle: React.CSSProperties = {
    width: size,
    height: size,
    borderRadius: radius,
    position: "relative",
    overflow: "hidden",
    flexShrink: 0,
    background: logo?.bg ?? (logo && logo.scale ? "transparent" : "var(--panel-2)"),
    border: active ? "1px solid var(--brand-border)" : "1px solid var(--border)",
    boxShadow: active ? "0 0 0 2px var(--brand-soft)" : undefined,
  };

  if (logo || isCodex || isVscodeExt) {
    return (
      <div style={tileStyle} aria-hidden="true">
        {logo ? (
          logo.scale ? (
            <img
              src={logo.src}
              alt=""
              draggable={false}
              style={{
                position: "absolute",
                left: "50%",
                top: "50%",
                width: `${logo.scale * 100}%`,
                height: `${logo.scale * 100}%`,
                transform: "translate(-50%, -50%)",
                objectFit: "cover",
                display: "block",
              }}
            />
          ) : (
            <img
              src={logo.src}
              alt=""
              draggable={false}
              style={{
                position: "absolute",
                left: "50%",
                top: "50%",
                width: `${(1 - 2 * (logo.inset ?? 0)) * 100}%`,
                height: `${(1 - 2 * (logo.inset ?? 0)) * 100}%`,
                transform: "translate(-50%, -50%)",
                objectFit: "contain",
                display: "block",
              }}
            />
          )
        ) : isVscodeExt ? (
          <svg
            viewBox="2.1 0.63 19.8 22.74"
            style={{
              position: "absolute",
              left: "50%",
              top: "50%",
              width: "64%",
              height: "64%",
              transform: "translate(-50%, -50%)",
              color: "var(--text)",
              display: "block",
            }}
            fill="currentColor"
          >
            <path fillRule="evenodd" clipRule="evenodd" d={VSCODE_EXT_GLYPH_PATH} />
          </svg>
        ) : (
          <svg
            viewBox="0 0 180 180"
            style={{
              position: "absolute",
              left: "50%",
              top: "50%",
              width: "60%",
              height: "60%",
              transform: "translate(-50%, -50%)",
              color: "var(--text)",
              display: "block",
            }}
            fill="currentColor"
          >
            <path d={CODEX_GLYPH_PATH} />
          </svg>
        )}
      </div>
    );
  }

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
