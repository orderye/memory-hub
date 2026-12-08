package main

import (
	"log"

	"github.com/egoist/mygo"
)

func main() {
	hub := newHub()
	mygo.Bind(hub)

	mygo.App.WhenReady(func() {
		mygo.NewWindow(mygo.WindowOptions{
			Title:           "记忆中枢",
			Width:           1040,
			Height:          680,
			MinWidth:        640,
			MinHeight:       420,
			TitleBarStyle:   mygo.TitleBarHidden,
			TitleBarHeight:  40,
			BackgroundColor: "light-dark(#f6f7f9, #0f1115)",
			StateKey:        "main",
			URL:             "/",
		})
		go hub.watch()
		if hub.Config().AutoStart {
			go func() {
				if err := hub.Start(); err != nil {
					log.Printf("启动失败: %v", err)
				}
			}()
		}
	})

	mygo.App.OnWillQuit(func(*mygo.QuitEvent) {
		if err := hub.Stop(); err != nil {
			log.Printf("停止失败: %v", err)
		}
	})

	if err := mygo.App.Run(); err != nil {
		log.Fatal(err)
	}
}
