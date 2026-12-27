import Foundation
import os

#if canImport(ActivityKit)
@preconcurrency import ActivityKit

@available(iOS 16.1, *)
struct ZniffCaptureActivityAttributes: ActivityAttributes, Sendable {
    struct ContentState: Codable, Hashable, Sendable {
        let mode: String
        let mitmFlows: UInt64
        let bytesIn: UInt64
        let bytesOut: UInt64
        let memoryPressure: Bool
        let startedAt: Date
    }
}
#endif

/// Manages the optional `ActivityKit` Live Activity reflecting active tunnel capture telemetry.
/// Safely no-ops on iOS 16.0, when Live Activities are disabled, or when no Widget extension exists.
@MainActor
final class CaptureLiveActivityController {
    private let logger = Logger(subsystem: "dev.zniff.app", category: "LiveActivity")
    private let updateThrottleSeconds: TimeInterval = 3.0

    private var lastMode: String?
    private var lastMemoryPressure: Bool?
    private var lastMitmFlows: UInt64 = 0
    private var lastBytesIn: UInt64 = 0
    private var lastBytesOut: UInt64 = 0
    private var lastUpdateAt: Date?
    private var sessionStartedAt: Date?
    private var activeActivityID: String?
    private var endingActivityIDs: Set<String> = []

    func syncConnected(mode: String, startedAt: Date?, memoryPressure: Bool) {
        let resolvedStart = sessionStartedAt ?? startedAt ?? Date()
        sessionStartedAt = resolvedStart
        upsertActivity(
            mode: mode,
            mitmFlows: lastMitmFlows,
            bytesIn: lastBytesIn,
            bytesOut: lastBytesOut,
            memoryPressure: memoryPressure,
            startedAt: resolvedStart,
            force: true
        )
    }

    func updateMode(_ mode: String, startedAt: Date?, memoryPressure: Bool) {
        guard lastMode != mode || lastMemoryPressure != memoryPressure else { return }
        let resolvedStart = sessionStartedAt ?? startedAt ?? Date()
        sessionStartedAt = resolvedStart
        upsertActivity(
            mode: mode,
            mitmFlows: lastMitmFlows,
            bytesIn: lastBytesIn,
            bytesOut: lastBytesOut,
            memoryPressure: memoryPressure,
            startedAt: resolvedStart,
            force: true
        )
    }

    func updateStats(
        mode: String,
        mitmFlows: UInt64,
        bytesIn: UInt64,
        bytesOut: UInt64,
        memoryPressure: Bool,
        startedAt: Date?
    ) {
        let resolvedStart = sessionStartedAt ?? startedAt ?? Date()
        sessionStartedAt = resolvedStart
        lastMitmFlows = mitmFlows
        lastBytesIn = bytesIn
        lastBytesOut = bytesOut

        let stateChanged = lastMode != mode || lastMemoryPressure != memoryPressure
        let elapsed = lastUpdateAt.map { Date().timeIntervalSince($0) } ?? .infinity
        guard stateChanged || elapsed >= updateThrottleSeconds else {
            return
        }

        upsertActivity(
            mode: mode,
            mitmFlows: mitmFlows,
            bytesIn: bytesIn,
            bytesOut: bytesOut,
            memoryPressure: memoryPressure,
            startedAt: resolvedStart,
            force: stateChanged
        )
    }

    func endAll() {
        lastMode = nil
        lastMemoryPressure = nil
        lastMitmFlows = 0
        lastBytesIn = 0
        lastBytesOut = 0
        lastUpdateAt = nil
        sessionStartedAt = nil
        activeActivityID = nil

        #if canImport(ActivityKit)
        guard #available(iOS 16.1, *) else { return }
        guard #available(iOS 16.2, *) else { return }
        let activities = Activity<ZniffCaptureActivityAttributes>.activities
        guard !activities.isEmpty else { return }
        for activity in activities {
            let id = activity.id
            endingActivityIDs.insert(id)
            Task { @MainActor [weak self] in
                await activity.end(nil, dismissalPolicy: .immediate)
                self?.endingActivityIDs.remove(id)
            }
        }
        #endif
    }

    private func upsertActivity(
        mode: String,
        mitmFlows: UInt64,
        bytesIn: UInt64,
        bytesOut: UInt64,
        memoryPressure: Bool,
        startedAt: Date,
        force: Bool
    ) {
        #if canImport(ActivityKit)
        guard #available(iOS 16.1, *) else { return }
        guard ActivityAuthorizationInfo().areActivitiesEnabled else { return }
        guard #available(iOS 16.2, *) else { return }

        let now = Date()
        if !force, let lastUpdateAt, now.timeIntervalSince(lastUpdateAt) < updateThrottleSeconds {
            return
        }

        lastMode = mode
        lastMemoryPressure = memoryPressure
        lastUpdateAt = now

        let state = ZniffCaptureActivityAttributes.ContentState(
            mode: mode,
            mitmFlows: mitmFlows,
            bytesIn: bytesIn,
            bytesOut: bytesOut,
            memoryPressure: memoryPressure,
            startedAt: startedAt
        )
        let content = ActivityContent(state: state, staleDate: nil)
        let activeActivities = Activity<ZniffCaptureActivityAttributes>.activities.filter {
            $0.activityState == .active && !endingActivityIDs.contains($0.id)
        }
        let existing = activeActivities.first {
            $0.id == activeActivityID
        } ?? activeActivities.first

        if let existing {
            activeActivityID = existing.id
            Task { @MainActor in
                await existing.update(content)
            }
            return
        }

        do {
            let created = try Activity.request(
                attributes: ZniffCaptureActivityAttributes(),
                content: content,
                pushType: nil
            )
            activeActivityID = created.id
        } catch {
            logger.debug("Live Activity request skipped: \(error.localizedDescription, privacy: .public)")
        }
        #endif
    }
}
