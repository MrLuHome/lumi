/**
 * 键盘快捷键的**纯判定**部分。
 *
 * 抽出来是为了能直接单测：快捷键一旦退化成「按了没反应」或「抢走浏览器默认行为」，
 * 单测必须能抓到，而不是只能靠手工点。
 */

/** 焦点在可编辑控件里：快捷键应让位给输入框自己。 */
export function isTypingTarget(target: EventTarget | null): boolean {
  return (
    target instanceof HTMLElement &&
    (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.isContentEditable)
  );
}

/**
 * 焦点在按钮/链接等可激活控件上时，空格是「按下这个控件」。
 * 抢走它会让键盘用户无法用空格触发按钮。
 */
export function isActivatableTarget(target: EventTarget | null): boolean {
  return (
    target instanceof HTMLElement &&
    (target.tagName === "BUTTON" ||
      target.tagName === "SELECT" ||
      target.tagName === "A" ||
      target.getAttribute("role") === "button")
  );
}

/** 只读判定所需的最小信息：从真实元素或测试替身里取。 */
export interface KeyTargetShape {
  tagName?: string;
  role?: string | null;
  contentEditable?: boolean;
}

/**
 * 从真实键盘事件的目标取出判定信息。
 *
 * 刻意不用 `instanceof HTMLElement`：非浏览器环境（单测/SSR）里没有这个构造器，
 * 这里只读结构性字段，拿不到就当「画布空白处」处理。
 */
export function keyTargetShape(target: EventTarget | null): KeyTargetShape {
  if (!target || typeof target !== "object") return {};
  const node = target as {
    tagName?: unknown;
    role?: unknown;
    isContentEditable?: unknown;
    getAttribute?: (name: string) => string | null;
  };
  const role =
    typeof node.role === "string"
      ? node.role
      : typeof node.getAttribute === "function"
        ? node.getAttribute("role")
        : null;
  return {
    tagName: typeof node.tagName === "string" ? node.tagName.toUpperCase() : undefined,
    role,
    contentEditable: node.isContentEditable === true,
  };
}

/** 把可判定的元素抽成纯字段，便于在无 DOM 环境下单测。 */
export function describeTarget(target: KeyTargetShape | null | undefined): KeyTargetShape {
  if (!target) return {};
  return {
    tagName: typeof target.tagName === "string" ? target.tagName.toUpperCase() : undefined,
    role: target.role ?? null,
    contentEditable: target.contentEditable === true,
  };
}

/** 纯字段版：是否在输入控件里。 */
export function isTypingShape(shape: KeyTargetShape | null | undefined): boolean {
  const { tagName, contentEditable } = describeTarget(shape);
  return Boolean(contentEditable) || tagName === "INPUT" || tagName === "TEXTAREA";
}

/** 纯字段版：是否在可激活控件上。 */
export function isActivatableShape(shape: KeyTargetShape | null | undefined): boolean {
  const { tagName, role } = describeTarget(shape);
  return (
    tagName === "BUTTON" || tagName === "SELECT" || tagName === "A" || role === "button"
  );
}

/**
 * 空格是否该被当作「按住看原图」。
 *
 * 排除三种情况：
 * 1. 带修饰键（⌘/⌃ + 空格是系统快捷键，例如 Spotlight）；
 * 2. 焦点在输入框里（空格是打空格）；
 * 3. 焦点在按钮上（空格是按下该按钮）。
 */
export function spaceHoldsOriginal(
  target: KeyTargetShape | null | undefined,
  options: { mod: boolean },
): boolean {
  if (options.mod) return false;
  if (isTypingShape(target)) return false;
  if (isActivatableShape(target)) return false;
  return true;
}
