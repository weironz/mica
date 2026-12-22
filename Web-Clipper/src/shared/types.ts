/**
 * Shared types across content scripts, popup, options, and background worker.
 * `HtmlNode` mirrors `crates/md-core/src/html/paste.rs` verbatim.
 */

export type HtmlNode =
  | { t: string }
  | { e: string; a?: Record<string, string>; c?: HtmlNode[] }
  | { m: string };

export type ClipMode = 'article' | 'selection' | 'highlights' | 'bookmark';

export interface PageHighlight {
  id: string;
  text: string;
  createdAt: string;
}

export interface ClipWarning {
  code: 'wechat_paywall_truncated' | 'feishu_virtual_scroll' | 'empty_content' | 'fallback_used' | string;
  message: string;
}

export interface ExtractedPage {
  adapterId: string;
  mode: ClipMode;
  title: string;
  url: string;
  author?: string;
  siteName?: string;
  publishedAt?: string;
  excerpt?: string;
  coverImage?: string;
  contentNode: HtmlNode;
  imageUrls: string[];
  hasSelection: boolean;
  warnings: ClipWarning[];
}

export interface ServerProfile {
  id: string;
  name: string;
  baseUrl: string;
  token: string;
  defaultWorkspaceId?: string;
  defaultFolderId?: string | null;
  defaultTags: string[];
  rehostImages: boolean;
}

export interface WorkspaceSummary {
  id: string;
  name: string;
  role?: string;
  encryption_mode?: string;
}

export interface ViewSummary {
  id: string;
  workspace_id: string;
  parent_view_id: string | null;
  object_id: string;
  object_type: 'folder' | 'page' | 'document' | string;
  name: string;
  icon?: string | null;
  position?: string;
  is_deleted?: boolean;
}

export interface FolderOption {
  id: string;
  name: string;
  icon?: string | null;
  parentId: string | null;
  depth: number;
  pathLabel: string;
  hasChildren: boolean;
  pageCount: number;
}

export interface ImageBlockRef {
  blockId: string;
  url: string;
}

export interface FailedImageRecord {
  blockId: string;
  url: string;
  error: string;
}

export interface ClipHistoryItem {
  id: string;
  createdAt: string;
  serverId: string;
  serverBaseUrl: string;
  workspaceId: string;
  workspaceName: string;
  documentId: string;
  viewId: string;
  title: string;
  sourceUrl: string;
  totalImages: number;
  rehostedImages: number;
  failedImages: FailedImageRecord[];
  status: 'saving' | 'rehosting' | 'done' | 'partial' | 'error';
  errorMessage?: string;
}

export interface ExtensionSettings {
  servers: ServerProfile[];
  activeServerId: string | null;
  allowBrowserImageFallback: boolean;
  defaultIcon: string;
  history: ClipHistoryItem[];
}

export interface SaveClipRequest {
  serverId: string;
  workspaceId: string;
  workspaceName: string;
  parentFolderId: string | null;
  title: string;
  icon: string;
  sourceUrl: string;
  markdown: string;
  rehostImages: boolean;
  includeCover?: boolean;
}

export interface SaveClipResponse {
  ok: true;
  historyId: string;
  documentId: string;
  viewId: string;
  openUrl: string;
  totalImages: number;
}

export interface ErrorResponse {
  ok: false;
  error: string;
}

export type RuntimeMessage =
  | { type: 'SAVE_CLIP'; payload: SaveClipRequest }
  | { type: 'RETRY_FAILED_IMAGES'; payload: { historyId: string } }
  | { type: 'GET_WORKSPACES'; payload: { serverId: string } }
  | { type: 'GET_FOLDERS'; payload: { serverId: string; workspaceId: string } }
  | { type: 'CHECK_SERVER_HEALTH'; payload: { baseUrl: string; token?: string } }
  | { type: 'START_WEB_AUTH'; payload: { baseUrl: string; name?: string } }
  | { type: 'GET_PAGE_HIGHLIGHTS'; payload: { url: string } }
  | { type: 'ADD_PAGE_HIGHLIGHT'; payload: { url: string; text: string } }
  | { type: 'REMOVE_PAGE_HIGHLIGHT'; payload: { url: string; id: string } }
  | { type: 'CLEAR_PAGE_HIGHLIGHTS'; payload: { url: string } }
  | { type: 'GET_HISTORY' };
