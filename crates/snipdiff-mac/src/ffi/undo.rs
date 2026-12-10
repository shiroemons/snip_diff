//! 取り消しの管理（`NSUndoManager`）に、ブロックで戻す操作を登録する。

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::runtime::AnyObject;
use objc2_foundation::NSUndoManager;

use super::guarded;

/// 取り消したときに `revert` を呼ぶ操作を `undo` に登録する。
///
/// `target` は取り消しの管理が弱参照で持つ目印で、`revert` には渡さない。`revert` の中で同じ形の操作を
/// 登録し直すと、それがやり直しになる。ブロックは取り消しの管理が持ち続けるので、`revert` には
/// ウィンドウを強参照で持たせない（循環して解放されなくなる）。
pub(crate) fn register(undo: &NSUndoManager, target: &AnyObject, revert: impl Fn() + 'static) {
    let block = RcBlock::new(move |_target: NonNull<AnyObject>| {
        guarded("取り消しの操作", &revert);
    });
    // SAFETY: ブロックは受け取った target を使わないので、target はどの型のオブジェクトでもよい。
    unsafe { undo.registerUndoWithTarget_handler(target, &block) };
}
