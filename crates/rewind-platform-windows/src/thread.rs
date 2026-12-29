use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetProcessAffinityMask, IDLE_PRIORITY_CLASS,
    MEMORY_PRIORITY_INFORMATION, MEMORY_PRIORITY_LOW, PROCESS_INFORMATION_CLASS,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE, ProcessMemoryPriority, ProcessPowerThrottling,
    SetPriorityClass, SetProcessAffinityMask, SetProcessInformation, SetThreadPriority,
    THREAD_MODE_BACKGROUND_BEGIN, THREAD_PRIORITY_ABOVE_NORMAL,
};

pub fn enter_background_mode() {
    if let Err(error) =
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }
    {
        tracing::warn!("cannot lower the thread priority: {error}");
    }
}

/// For the thread that hands frames to the encoder: it has little to do, but a game that uses every
/// processor must not make it late.
pub fn stay_on_time() {
    if let Err(error) =
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) }
    {
        tracing::warn!("cannot raise the thread priority: {error}");
    }
}

/// Runs the whole process at idle CPU priority with low memory priority, saving power, on at most
/// half of the logical processors. Background mode is left out: it throttles encoding about fifty times.
pub fn enter_idle_process_mode() {
    let process = unsafe { GetCurrentProcess() };
    if let Err(error) = unsafe { SetPriorityClass(process, IDLE_PRIORITY_CLASS) } {
        tracing::warn!("cannot lower the process priority: {error}");
    }
    let memory = MEMORY_PRIORITY_INFORMATION {
        MemoryPriority: MEMORY_PRIORITY_LOW,
    };
    let slower = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    };
    set(ProcessMemoryPriority, &memory);
    set(ProcessPowerThrottling, &slower);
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

fn set<T>(class: PROCESS_INFORMATION_CLASS, value: &T) {
    let value_ptr = std::ptr::from_ref(value).cast();
    let size = size_of::<T>() as u32;
    if let Err(error) =
        unsafe { SetProcessInformation(GetCurrentProcess(), class, value_ptr, size) }
    {
        tracing::warn!(?class, "cannot run the process more quietly: {error}");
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
