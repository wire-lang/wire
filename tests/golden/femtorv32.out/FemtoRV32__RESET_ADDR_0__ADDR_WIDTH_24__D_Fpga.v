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
    wire [31:0] _t4 = _t12;
    wire [31:0] _t13;
    wire [31:0] _t5 = _t13;
    wire [3:0] _t14;
    wire [3:0] _t6 = _t14;
    wire _t15;
    wire _t7 = _t15;
    wire _t8 = reset;
    wire [31:0] _t9 = mem_rdata;
    wire _t10 = mem_rbusy;
    wire _t11 = mem_wbusy;
    Quark__RESET_ADDR_0__ADDR_WIDTH_24__D_Fpga core (.clk(clk), .reset(_t8), .bus_rdata(_t9), .bus_rbusy(_t10), .bus_wbusy(_t11), .bus_addr(_t12), .bus_wdata(_t13), .bus_wmask(_t14), .bus_rstrb(_t15));
    assign mem_addr = _t4;
    assign mem_wdata = _t5;
    assign mem_wmask = _t6;
    assign mem_rstrb = _t7;
endmodule
