`timescale 1ns / 1ns
module FemtoRV32__RESET_ADDR_0__ADDR_WIDTH_24__D_Fpga (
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
    wire [31:0] _t12;
    wire [31:0] _t13;
    wire [3:0] _t14;
    wire _t15;
    Quark__RESET_ADDR_0__ADDR_WIDTH_24__D_Fpga core (.clk(clk), .reset(reset), .bus_rdata(mem_rdata), .bus_rbusy(mem_rbusy), .bus_wbusy(mem_wbusy), .bus_addr(_t12), .bus_wdata(_t13), .bus_wmask(_t14), .bus_rstrb(_t15));
    assign mem_addr = _t12;
    assign mem_wdata = _t13;
    assign mem_wmask = _t14;
    assign mem_rstrb = _t15;
endmodule
