// [GravitexAI] 超级管理员账号：修改密码（改完其他地方登录的超管会下线）
import { useState } from 'react';
import { request as invoke } from '../../utils/request';
import { showToast } from '../common/ToastContainer';

export default function AdminAccountCard() {
    const [oldPwd, setOldPwd] = useState('');
    const [newPwd, setNewPwd] = useState('');
    const [confirmPwd, setConfirmPwd] = useState('');
    const [busy, setBusy] = useState(false);

    const save = async () => {
        if (newPwd !== confirmPwd) {
            showToast('两次输入的新密码不一样', 'error');
            return;
        }
        setBusy(true);
        try {
            await invoke('change_admin_password', { old_password: oldPwd, new_password: newPwd });
            showToast('超管密码已修改，其他地方登录的超管已下线', 'success');
            setOldPwd('');
            setNewPwd('');
            setConfirmPwd('');
        } catch (err) {
            showToast(`${err}`, 'error');
        } finally {
            setBusy(false);
        }
    };

    const input = 'w-40 px-2 py-1.5 rounded-lg border border-gray-200 dark:border-base-300 bg-white dark:bg-base-200 text-xs';
    return (
        <div className="bg-white dark:bg-base-100 rounded-xl p-5 border border-gray-100 dark:border-base-200 shadow-sm">
            <div className="text-sm font-bold text-gray-900 dark:text-gray-100">超级管理员</div>
            <div className="mt-1 text-xs text-gray-500">后台用「账号 + 密码」登录，初始账号在服务器 .env 的 AGM_ADMIN_USERNAME / AGM_ADMIN_PASSWORD（只在第一次启动时生效，之后以这里改的为准）。</div>
            <div className="mt-3 flex flex-wrap items-center gap-2">
                <input type="password" autoComplete="current-password" className={input} placeholder="原密码" value={oldPwd} onChange={e => setOldPwd(e.target.value)} />
                <input type="password" autoComplete="new-password" className={input} placeholder="新密码，至少 8 位" value={newPwd} onChange={e => setNewPwd(e.target.value)} />
                <input type="password" autoComplete="new-password" className={input} placeholder="再输一次新密码" value={confirmPwd} onChange={e => setConfirmPwd(e.target.value)} />
                <button
                    type="button"
                    disabled={busy || !oldPwd || newPwd.length < 8 || !confirmPwd}
                    className="px-3 py-1.5 rounded-lg text-xs font-semibold bg-blue-600 text-white hover:bg-blue-700 disabled:opacity-50"
                    onClick={save}
                >
                    修改密码
                </button>
            </div>
        </div>
    );
}
