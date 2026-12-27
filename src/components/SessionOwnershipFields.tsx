import type { ReactNode } from "react";
import { folderKey } from "@/lib/platformManifest";
import { matchSpaceByWorkspace } from "@/lib/adapters/mappers";
import type { ToolSessionSpace } from "@/lib/adapters/toolSessionAdapter";
import { Field, inputStyle } from "./ui";

/** 所属空间下拉选项的 value：空间 id + 该空间绑定的工作目录（用 NUL 分隔，避免路径里的冒号 / 反斜杠冲突）。 */
const OPTION_SEP = "\u0000";

function optionValue(spaceId: string, folder: string): string {
  return `${spaceId}${OPTION_SEP}${folder}`;
}

function baseName(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, "");
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] || trimmed;
}

/** 空间绑定多个目录时在选项里带上目录名（同名时用完整路径区分），单目录空间只显示空间名。 */
function folderOptionLabel(space: ToolSessionSpace, folder: string): string {
  if (space.folders.length <= 1) return space.name;
  const base = baseName(folder);
  const duplicated = space.folders.filter((f) => baseName(f).toLowerCase() === base.toLowerCase()).length > 1;
  return duplicated ? `${space.name} · ${folder}` : `${space.name} · ${base}`;
}

/**
 * 「编辑会话」里的归属字段公共组件（工具平台会话页与 AI 工具会话页共用）：
 * - 所属空间：列出空间管理里仍然活跃的空间，归属按会话的工作目录（folderKey 精确匹配）；
 * - 空间绑定多个工作目录时，每个目录作为该空间下的独立选项（「空间名 · 目录名」），选中即把会话迁到该目录；
 * - 同一目录若被多个重复空间绑定，只保留第一个（与 matchSpaceByWorkspace 同口径），避免出现选中却不生效的死选项。
 *
 * 平台差异（提示文案、是否支持归属等）通过 props / children 注入，不写平台分支。
 */
export function SessionOwnershipFields({
  spaces,
  workspace,
  onChange,
  disabled,
  noWorkspaceTool = false,
  topNotice,
  spaceHint,
  children,
}: {
  spaces: ToolSessionSpace[];
  workspace: string;
  onChange: (next: string) => void;
  disabled: boolean;
  /** 该工具的会话记录不保存工作目录（如 Antigravity）：禁用归属选择。 */
  noWorkspaceTool?: boolean;
  /** 顶部提示（例如工具不支持修改工作目录的说明）。 */
  topNotice?: ReactNode;
  spaceHint?: string;
  /** 所属空间字段下方的平台扩展内容（如迁移提醒）。 */
  children?: ReactNode;
}) {
  const next = workspace.trim();
  const matched = matchSpaceByWorkspace(spaces, next);
  const locked = disabled || noWorkspaceTool;
  const selectedFolder =
    matched && next
      ? matched.folders.find((f) => folderKey(f) === folderKey(next)) ?? matched.folders[0]
      : "";
  const value = matched && selectedFolder ? optionValue(matched.id, selectedFolder) : "";

  // 按归一目录去重：与 matchSpaceByWorkspace（取第一个匹配空间）保持一致。
  const seenFolders = new Set<string>();
  const seenEmptySpaces = new Set<string>();
  const options = spaces.flatMap((sp) => {
    if (sp.folders.length === 0) {
      if (seenEmptySpaces.has(sp.id)) return [];
      seenEmptySpaces.add(sp.id);
      return [
        <option key={sp.id} value={`${sp.id}${OPTION_SEP}`} disabled>
          {sp.name}（未绑定工作目录）
        </option>,
      ];
    }
    return sp.folders.flatMap((f) => {
      const k = folderKey(f);
      if (!k || seenFolders.has(k)) return [];
      seenFolders.add(k);
      return [
        <option key={optionValue(sp.id, f)} value={optionValue(sp.id, f)}>
          {folderOptionLabel(sp, f)}
        </option>,
      ];
    });
  });

  return (
    <div className="flex flex-col gap-3.5">
      {topNotice}
      <Field label="所属空间" hint={spaceHint}>
        <select
          aria-label="所属空间"
          style={inputStyle}
          value={value}
          disabled={locked}
          onChange={(e) => {
            const raw = e.target.value;
            const idx = raw.indexOf(OPTION_SEP);
            if (idx < 0) return;
            const folder = raw.slice(idx + OPTION_SEP.length);
            if (folder) onChange(folder);
          }}
        >
          {value === "" ? <option value="">未归入空间</option> : null}
          {options}
        </select>
      </Field>

      {children}
    </div>
  );
}
