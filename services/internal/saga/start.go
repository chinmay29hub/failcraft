package saga

import (
	"context"
	"errors"

	enumspb "go.temporal.io/api/enums/v1"
	"go.temporal.io/api/serviceerror"
	"go.temporal.io/sdk/client"
	"go.temporal.io/sdk/worker"
)

// Start begins the workflow with ID = idempotency key. A second start with the same key replays: it returns the
// existing execution's handle instead of an error.
func Start(ctx context.Context, c client.Client, in Input) (client.WorkflowRun, error) {
	run, err := c.ExecuteWorkflow(ctx, client.StartWorkflowOptions{
		ID: in.Key, TaskQueue: TaskQueue, WorkflowIDReusePolicy: enumspb.WORKFLOW_ID_REUSE_POLICY_REJECT_DUPLICATE,
	}, workflowName.Name, in)
	var started *serviceerror.WorkflowExecutionAlreadyStarted
	if errors.As(err, &started) {
		return c.GetWorkflow(ctx, in.Key, ""), nil
	}
	return run, err
}

// NewWorker registers the saga with `slots` concurrent activities (the config's worker slots).
func NewWorker(c client.Client, slots int, p Policy, a *Impl) worker.Worker {
	w := worker.New(c, TaskQueue, worker.Options{MaxConcurrentActivityExecutionSize: slots})
	w.RegisterWorkflowWithOptions(OrderSaga(p), workflowName)
	w.RegisterActivity(a)
	return w
}
