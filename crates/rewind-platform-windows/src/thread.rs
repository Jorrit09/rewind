use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetProcessAffinityMask, IDLE_PRIORITY_CLASS,
    MEMORY_PRIORITY_INFORMATION, MEMORY_PRIORITY_LOW, ProcessMemoryPriority, SetPriorityClass,
    SetProcessAffinityMask, SetProcessInformation, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
};

pub fn enter_background_mode() {
    if let Err(error) =
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }
    {
        tracing::warn!("cannot lower the thread priority: {error}");
    }
}

/// Runs the whole process at idle CPU priority with low memory priority, on at most half of the
/// logical processors. Background mode is left out: it throttles encoding about fifty times.
pub fn enter_idle_process_mode() {
    let process = unsafe { GetCurrentProcess() };
    if let Err(error) = unsafe { SetPriorityClass(process, IDLE_PRIORITY_CLASS) } {
        tracing::warn!("cannot lower the process priority: {error}");
    }
    let memory = MEMORY_PRIORITY_INFORMATION {
        MemoryPriority: MEMORY_PRIORITY_LOW,
    };
    if let Err(error) = unsafe {
        SetProcessInformation(
            process,
            ProcessMemoryPriority,
            std::ptr::from_ref(&memory).cast(),
            size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        )
    } {
        tracing::warn!("cannot lower the memory priority: {error}");
    }
    let (mut allowed, mut system) = (0usize, 0usize);
    if unsafe { GetProcessAffinityMask(process, &mut allowed, &mut system) }.is_ok() {
        let half = upper_half(allowed);
        if half != allowed
            && let Err(error) = unsafe { SetProcessAffinityMask(process, half) }
        {
            tracing::warn!("cannot limit the processors: {error}");
        }
    }
}

fn upper_half(mask: usize) -> usize {
    let keep = (mask.count_ones() / 2).max(1);
    let mut result = 0;
    let mut kept = 0;
    for bit in (0..usize::BITS).rev() {
        if kept == keep {
            break;
        }
        if mask & (1 << bit) != 0 {
            result |= 1 << bit;
            kept += 1;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_upper_half_of_the_processors() {
        assert_eq!(upper_half(0b1111_1111), 0b1111_0000);
        assert_eq!(upper_half(0b1), 0b1);
        assert_eq!(upper_half(0b11), 0b10);
        assert_eq!(upper_half(0b1011_0110), 0b1010_0000);
        assert_eq!(upper_half(0), 0);
    }
}
