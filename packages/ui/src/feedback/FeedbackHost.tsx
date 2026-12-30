import { lazy, memo, Suspense, useEffect, useState } from "react";
import type { IFeedbackService } from "@nibi/services";
import type { IPlatformService } from "@nibi/shared";
import { useFeedbackStore } from "@/feedback/feedbackStore.js";
import {
  getFeedbackSubmissionJobsSnapshot,
  subscribeFeedbackSubmissionJobs,
} from "@/feedback/feedbackSubmissionJob.js";

const LazyFeedbackCenter = lazy(() =>
  import("@/feedback/FeedbackCenter.js").then((module) => ({ default: module.FeedbackCenter })),
);

export const FeedbackHost = memo(function FeedbackHost({
  feedbackService,
  platform,
}: {
  feedbackService?: IFeedbackService;
  platform: IPlatformService;
}) {
  const open = useFeedbackStore((state) => state.open);
  const featureRequestOpen = useFeedbackStore((state) => state.featureRequestOpen);
  const submissionJobId = useFeedbackStore((state) => state.submissionJobId);
  const [hasBackgroundJobs, setHasBackgroundJobs] = useState(
    () => getFeedbackSubmissionJobsSnapshot().length > 0,
  );
  const [activated, setActivated] = useState(false);

  useEffect(() => {
    const subscription = subscribeFeedbackSubmissionJobs((jobs) => {
      if (jobs.length > 0) setHasBackgroundJobs(true);
    });
    return () => subscription.dispose();
  }, []);

  const activeNow = open || featureRequestOpen || submissionJobId !== null || hasBackgroundJobs;
  useEffect(() => {
    if (activeNow) setActivated(true);
  }, [activeNow]);

  if (!feedbackService || (!activated && !activeNow)) {
    return null;
  }

  return (
    <Suspense fallback={null}>
      <LazyFeedbackCenter feedbackService={feedbackService} platform={platform} />
    </Suspense>
  );
});
