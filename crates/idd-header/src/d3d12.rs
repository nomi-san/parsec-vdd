//! A program that reads through Direct3D 12: the header gives it handles, and
//! the opening and the reading are its own.

use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::time::Duration;

use parsec_idd_proto::frames::Pointer;
use windows::Win32::Foundation::{E_INVALIDARG, HANDLE};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12CreateDevice, ID3D12CommandAllocator, ID3D12CommandQueue,
    ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
use windows::core::Interface;

use super::driver::{self, Readers};
use super::header::{Driver, Object, PICTURE, POINTER, Said, Taken};
use super::scenes::{
    GREEN, LAST_SLOT, RED, Reader, Swapchain, monitor, share, source, texture, warp,
};
use super::{NoFrames, Waited};

/// Direct3D 12 on the picture's GPU, what it reads and what that's put in.
struct Reads {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    done: ID3D12Fence,
    asked: u64,
}

impl Reads {
    fn on(taken: &Taken) -> Self {
        // SAFETY: plain calls on what they made.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
            let adapter: IDXGIAdapter = factory.EnumAdapterByLuid(taken.gpu).unwrap();
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
            let device = device.unwrap();
            Self {
                queue: device
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())
                    .unwrap(),
                done: device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap(),
                device,
                asked: 0,
            }
        }
    }

    /// Open what `handle` is of.
    fn open<T: Interface>(&self, handle: OwnedHandle) -> T {
        let mut opened: Option<T> = None;
        // SAFETY: a live handle.
        unsafe {
            self.device
                .OpenSharedHandle(HANDLE(handle.as_raw_handle()), &mut opened)
                .unwrap();
        }
        opened.unwrap()
    }

    /// The first pixel of `texture`, read once `drawn` has reached `value`.
    fn pixel(&mut self, texture: &ID3D12Resource, drawn: &ID3D12Fence, value: u64) -> [u8; 4] {
        // SAFETY: live objects of one device, and a list that's done before
        // anything it uses goes.
        unsafe {
            let desc = texture.GetDesc();
            let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut size = 0;
            self.device.GetCopyableFootprints(
                &desc,
                0,
                1,
                0,
                Some(&mut footprint),
                None,
                None,
                Some(&mut size),
            );
            let mut buffer: Option<ID3D12Resource> = None;
            self.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_READBACK,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                        Width: size,
                        Height: 1,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut buffer,
                )
                .unwrap();
            let buffer = buffer.unwrap();
            let allocator: ID3D12CommandAllocator = self
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .unwrap();
            let list: ID3D12GraphicsCommandList = self
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .unwrap();
            let into = D3D12_TEXTURE_COPY_LOCATION {
                pResource: core::mem::transmute_copy(&buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: footprint,
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: core::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            list.CopyTextureRegion(&into, 0, 0, 0, &from, None);
            list.Close().unwrap();
            self.asked += 1;
            self.queue.Wait(drawn, value).unwrap();
            self.queue
                .ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            self.queue.Signal(&self.done, self.asked).unwrap();
            // With no event it returns once the fence is there.
            self.done
                .SetEventOnCompletion(self.asked, HANDLE::default())
                .unwrap();
            let mut mapped = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut mapped)).unwrap();
            let pixel = *mapped.cast::<[u8; 4]>();
            buffer.Unmap(0, None);
            pixel
        }
    }
}

#[test]
fn a_reader_of_its_own_opens_the_pictures_itself() {
    let _turn = LAST_SLOT.lock();
    let (theirs, slot, number) = (warp(), 15, 17);
    let channel = driver::ask(slot, &monitor(number), Readers::Users).unwrap();
    let mut sharing = share(source(slot, number, &theirs), &theirs);
    let driver = Driver::with_frames(&channel, 3);
    // A display that isn't there has no frames.
    assert_eq!(driver.frames(4, None).err(), Some(Said::NoDisplay));
    assert_eq!(driver.frames(u32::MAX, None).err(), Some(Said::NoDisplay));
    let mut frames = driver.frames(3, None).unwrap();
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    let (mut reads, mut last) = (None, 0);
    for colour in [RED, GREEN, RED, GREEN] {
        windows.show(&mut sharing, colour);
        assert_eq!(frames.wait(Duration::ZERO), Waited::Published);
        let taken = frames.next().unwrap().unwrap();
        assert!(taken.texture.is_null(), "no device, no texture");
        let into = texture(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM, false);
        let refused = NoFrames::Failed(E_INVALIDARG.into());
        assert_eq!(frames.copy(&taken, &into), Err(refused), "nor a copy");
        let reads = reads.get_or_insert_with(|| Reads::on(&taken));
        let handle = |object, number| frames.handle(object, number).unwrap();
        let fence: ID3D12Fence = reads.open(handle(Object::Fence, taken.swapchain));
        let picture: ID3D12Resource = reads.open(handle(Object::Buffer, taken.buffer));
        // SAFETY: a live queue and fence. To read is all it may.
        assert!(unsafe { reads.queue.Signal(&fence, 1_000) }.is_err());
        let [b, g, r, a] = reads.pixel(&picture, &fence, taken.sequence);
        assert_eq!([r, g, b, a], colour.map(|part| (part * 255.0) as u8));
        // Its own work done, it asks whether the picture was whole.
        assert!(frames.is_whole(&taken));
        assert!(frames.shares(taken.buffer));
        last = taken.buffer;
    }
    assert!(matches!(frames.next(), Ok(None)), "taken once");
    // Waiting for pictures alone, it isn't woken for the pointer.
    let pointer = Pointer {
        hardware: true,
        ..Default::default()
    };
    sharing.pointer(&pointer, &[]);
    assert_eq!(frames.wait_for(PICTURE, Duration::ZERO), Said::Nothing);
    assert_eq!(frames.wait_for(POINTER, Duration::ZERO), Said::Ok);
    windows.show(&mut sharing, RED);
    assert_eq!(frames.wait_for(POINTER, Duration::ZERO), Said::Nothing);
    assert_eq!(frames.wait_for(PICTURE, Duration::ZERO), Said::Ok);
    assert_eq!(frames.wait_for(0, Duration::ZERO), Said::BadArgument);
    // The swapchain gone, its buffers are to be let go, and aren't had again.
    drop(sharing);
    assert!(!frames.shares(last) && !frames.shares(0));
    assert_eq!(frames.handle(Object::Buffer, last).err(), Some(Said::Gone));
}
