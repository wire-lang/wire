`timescale 1ns / 1ns
module Count (
    input wire clk_pix,
    input wire rst_n,
    output wire [3:0] y
);
    /* verilator lint_off SYNCASYNCNET */
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [3:0] c;
    initial c = 4'd0;
    wire [3:0] _t0 = c;
    wire [3:0] _t2 = 4'd1;
    wire [3:0] _t3 = c + _t2;
    wire [3:0] _t4 = 4'd14;
    wire _t5 = c <= _t4;
    wire [3:0] _t6 = 4'd3;
    wire _t7 = c == _t6;
    always @(posedge clk_pix or negedge rst_n) begin
        if (!rst_n) begin
            c <= 4'd0;
        end else begin
            c <= _t3;
        end
    end
`ifndef SYNTHESIS
    reg _cover0;
    initial _cover0 = 1'b0;
    always @(posedge clk_pix) begin
        if (!(!rst_n)) begin
            if (!_t5) $error("bounded");
            if (_t7 && !_cover0) begin
                _cover0 <= 1'b1;
                $display("wire$cover %m 0");
            end
        end
    end
`endif
    assign y = _t0;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
    /* verilator lint_on SYNCASYNCNET */
endmodule
