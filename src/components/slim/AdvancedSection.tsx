import type { ReactNode } from "react";

/**
 * 可展开的「高级设置」区块。
 *
 * 产品要求：普通用户先看到主操作，专业参数收进可展开区域，不堆砌术语。
 * 用原生 <details> 实现：键盘可操作、无需额外 JS 状态，折叠时不影响主流程。
 */
export function AdvancedSection({
  title = "高级设置",
  children,
  defaultOpen = false,
}: {
  title?: string;
  children: ReactNode;
  defaultOpen?: boolean;
}) {
  return (
    <details className="advanced-section" open={defaultOpen}>
      <summary>{title}</summary>
      <div className="advanced-body">{children}</div>
    </details>
  );
}
