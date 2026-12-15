import { invoke } from '@tauri-apps/api/core';
import { isTauriRuntime } from './ipc';

export interface FwptAccountView {
  loggedIn: boolean;
  sub: string;
  name: string;
  email: string;
  role: string;
  storageMode?: 'osKeyring' | 'memoryPortable' | 'encryptedFallback' | 'none';
}

export interface FeedbackSubmitInput {
  category: 'bug' | 'feature' | 'ux' | 'license' | 'other';
  rating: number;
  title: string;
  content: string;
  contact: string;
  includeDiagnostics: boolean;
  diagnosticsSummary?: Record<string, unknown>;
}

export interface FeedbackTicketItem {
  id: number;
  ticket_no: string;
  app_key: string;
  app_name: string;
  category: string;
  rating: number;
  title: string;
  content: string;
  status: string;
  admin_reply: string;
  replied_at: string;
  user_read: boolean;
  created_at: string;
}

export interface FeedbackMineResponse {
  items: FeedbackTicketItem[];
  unread_count: number;
}

export async function getFwptAccount(): Promise<FwptAccountView> {
  if (!isTauriRuntime()) {
    return { loggedIn: false, sub: '', name: '', email: '', role: '', storageMode: 'none' };
  }
  return invoke<FwptAccountView>('get_fwpt_account_cmd');
}

export async function loginFwptAccount(account: string, password: string): Promise<FwptAccountView> {
  if (!isTauriRuntime()) {
    throw new Error('请在桌面客户端或官网 https://fwpt.cn 登录 FWPT 通行证账号 / Please sign in via ClearDiff Desktop or https://fwpt.cn');
  }
  return invoke<FwptAccountView>('login_fwpt_account_cmd', { account, password });
}

export async function registerFwptAccount(
  username: string,
  password: string,
  email: string,
): Promise<FwptAccountView> {
  if (!isTauriRuntime()) {
    throw new Error('请在桌面客户端或官网 https://fwpt.cn 注册 FWPT 通行证账号 / Please register via ClearDiff Desktop or https://fwpt.cn');
  }
  return invoke<FwptAccountView>('register_fwpt_account_cmd', { username, password, email });
}

export async function logoutFwptAccount(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke<void>('logout_fwpt_account_cmd');
  }
}

export async function deleteFwptAccount(password: string): Promise<string> {
  if (!isTauriRuntime()) {
    throw new Error('请在桌面客户端或官网个人中心执行注销账号 / Please delete your account from ClearDiff Desktop or https://fwpt.cn');
  }
  return invoke<string>('delete_fwpt_account_cmd', { password });
}

export async function submitAppFeedback(
  input: FeedbackSubmitInput,
): Promise<{ data?: { ticket_no?: string } }> {
  if (!isTauriRuntime()) {
    throw new Error('请先登录 FWPT 账号后再提交意见反馈 / Please sign in to submit feedback');
  }
  return invoke<{ data?: { ticket_no?: string } }>('submit_app_feedback_cmd', { input });
}

export async function listMyFeedbacks(): Promise<FeedbackMineResponse> {
  if (!isTauriRuntime()) {
    return { items: [], unread_count: 0 };
  }
  return invoke<FeedbackMineResponse>('list_my_feedbacks_cmd');
}

export async function markFeedbackRead(feedbackId: number | null, all = false): Promise<void> {
  if (isTauriRuntime()) {
    await invoke<void>('mark_feedback_read_cmd', { feedbackId, all });
  }
}
