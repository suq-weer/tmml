/**
 * 下载页「刷新」的跨组件信号。
 *
 * 下载页的各个分区由彼此独立的组件渲染（游戏版本卡片、内容浏览器、筛选栏…），
 * 刷新按钮无法直接触达未挂载的分区，因此提供一个自增令牌：
 * 需要重新拉取数据的组件 `watch` 该令牌，令牌变化即重置自身状态并重新请求。
 *
 * 注意：令牌只负责「让已挂载的组件重取数据」；真正的版本清单强制刷新由后端命令
 * `refresh_minecraft_versions` 完成（见 `libs/query_backend.ts`），二者需配合使用，
 * 且必须先 await 后端刷新，再自增令牌，否则分页查询仍会读到旧的内存缓存。
 */

import { ref } from "vue";

const token = ref(0);

/** 自增刷新令牌，通知所有订阅者重新拉取数据 */
export function bump_refresh(): void {
  token.value += 1;
}

/** 订阅刷新令牌（在 watch 中使用；只读，请勿直接修改） */
export function useRefreshToken() {
  return token;
}
