package main

import (
	"context"
	"image"
	"sync"
)

type diagram struct {
	img image.Image
	err error
}

// Async produces images in the background and remembers the results.
type Async struct {
	ctx  context.Context
	done chan struct{} // signalled when any job finishes
	mu   sync.Mutex
	got  map[string]*diagram // nil value: still running
	sem  chan struct{}       // limits slow jobs, such as mmdc
	wg   sync.WaitGroup
}

func newAsync(ctx context.Context) *Async {
	return &Async{ctx: ctx, done: make(chan struct{}, 1),
		got: map[string]*diagram{}, sem: make(chan struct{}, 2)}
}

// get returns the result for key, or nil after starting f if it is not ready.
func (a *Async) get(key string, slow bool, f func() (image.Image, error)) *diagram {
	a.mu.Lock()
	defer a.mu.Unlock()
	if d, ok := a.got[key]; ok {
		return d
	}
	a.got[key] = nil
	a.wg.Add(1)
	go func() {
		defer a.wg.Done()
		if slow {
			select {
			case a.sem <- struct{}{}:
				defer func() { <-a.sem }()
			case <-a.ctx.Done():
				return
			}
		}
		img, err := f()
		a.mu.Lock()
		a.got[key] = &diagram{img, err}
		a.mu.Unlock()
		select {
		case a.done <- struct{}{}:
		default:
		}
	}()
	return nil
}

// forget drops failures so that a reload retries them.
func (a *Async) forget() {
	a.mu.Lock()
	defer a.mu.Unlock()
	for k, d := range a.got {
		if d != nil && d.err != nil {
			delete(a.got, k)
		}
	}
}
