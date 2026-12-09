// FemtoRV32::<0, 24, Fpga>  (src/root.wire)
`timescale 1ns / 1ns
module FemtoRV32 (
    input wire clk,
    input wire [31:0] mem_rdata,
    input wire mem_rbusy,
    input wire mem_wbusy,
    input wire reset,
    output wire [31:0] mem_addr,
    output wire [31:0] mem_wdata,
    output wire [3:0] mem_wmask,
    output wire mem_rstrb
);
    wire [31:0] core_bus_addr;
    wire [31:0] core_bus_wdata;
    wire [3:0] core_bus_wmask;
    wire core_bus_rstrb;
    Quark__RESET_ADDR_0__ADDR_WIDTH_24__D_Fpga core (
        .clk(clk),
        .reset(reset),
        .bus_rdata(mem_rdata),
        .bus_rbusy(mem_rbusy),
        .bus_wbusy(mem_wbusy),
        .bus_addr(core_bus_addr),
        .bus_wdata(core_bus_wdata),
        .bus_wmask(core_bus_wmask),
        .bus_rstrb(core_bus_rstrb)
    );
    assign mem_addr = core_bus_addr;
    assign mem_wdata = core_bus_wdata;
    assign mem_wmask = core_bus_wmask;
    assign mem_rstrb = core_bus_rstrb;
endmodule
