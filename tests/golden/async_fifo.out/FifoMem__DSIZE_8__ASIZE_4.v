`timescale 1ns / 1ns
module FifoMem__DSIZE_8__ASIZE_4 (
    input wire wclk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire wrst_n,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire we,
    input wire [3:0] waddr,
    input wire [7:0] wdata,
    input wire [3:0] raddr,
    output wire [7:0] rdata
);
    /* verilator lint_off SYNCASYNCNET */
    reg [7:0] words [0:15];
    wire [3:0] _t5 = raddr;
    wire [3:0] _t6;
    wire [7:0] _t12 = words[_t6];
    wire [7:0] _t10 = _t12;
    wire [7:0] _t11;
    wire [7:0] _t4 = _t11;
    wire _t7 = 1'd1;
    wire _t8 = 1'd0;
    wire _t9 = we ? _t7 : _t8;
    always @(posedge wclk) begin
        if (_t9) words[waddr] <= wdata;
    end
    domain_cast #(.W(4)) raddr_in_wr (.x(_t5), .y(_t6));
    domain_cast #(.W(8)) _i1 (.x(_t10), .y(_t11));
    assign rdata = _t4;
    /* verilator lint_on SYNCASYNCNET */
endmodule
