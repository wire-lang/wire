`timescale 1ns / 1ns
module Regs (
    input wire clk,
    input wire rst,
    input wire we,
    input wire [1:0] waddr,
    input wire [7:0] wdata,
    input wire [1:0] raddr,
    output wire [7:0] rdata
);
    reg [31:0] file;
    initial file = 32'd0;
    wire [2:0] _t6 = 3'd0;
    wire [4:0] _t7 = {raddr, _t6};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] _t8 = file >> _t7;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t9 = _t8[7:0];
    wire [7:0] _t4 = _t9;
    wire [2:0] _t10 = 3'd0;
    wire [4:0] _t11 = {waddr, _t10};
    wire [31:0] _t12 = 32'd255;
    wire [31:0] _t13 = _t12 << _t11;
    wire [31:0] _t14 = ~_t13;
    wire [31:0] _t15 = file & _t14;
    wire [31:0] _t16 = {24'd0, wdata};
    wire [31:0] _t17 = _t16 << _t11;
    wire [31:0] _t18 = _t15 | _t17;
    wire [31:0] _t19 = we ? _t18 : file;
    always @(posedge clk) begin
        if (rst) begin
            file <= 32'd0;
        end else begin
            file <= _t19;
        end
    end
    assign rdata = _t4;
endmodule
