//! 執行緒共用的小工具。

use std::sync::{Mutex, MutexGuard, PoisonError};

/// 取鎖。別的執行緒握著鎖的時候 panic 過也照樣拿來用：這裡鎖的都是「存取一個值」，
/// 不會停在改一半的樣子；跟著 panic 只會讓好的那幾條執行緒也一起停掉。
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::lock;
    use std::sync::Mutex;

    #[test]
    fn 握著鎖的執行緒_panic_之後還拿得到() {
        let m = Mutex::new(1);
        std::thread::scope(|s| {
            let r = s.spawn(|| {
                let mut g = m.lock().unwrap();
                *g = 2;
                panic!("故意的");
            });
            assert!(r.join().is_err());
        });
        assert!(m.is_poisoned());
        assert_eq!(*lock(&m), 2);
    }
}
