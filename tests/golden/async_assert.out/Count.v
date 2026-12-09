// Count  (async_assert.wire)
`timescale 1ns / 1ns
module Count (
    /* verilator lint_off SYNCASYNCNET */
    input wire clk_pix,
    input wire rst_n,
    output wire [3:0] y
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [3:0] c;
    initial c = 4'd0;
    always @(posedge clk_pix or negedge rst_n) begin
        if (!rst_n) begin
            c <= 4'd0;
        end else begin
            c <= c + 4'd1;
        end
    end
`ifndef SYNTHESIS
    reg _cover0;
    initial _cover0 = 1'b0;
    always @(posedge clk_pix) begin
        if (!(!rst_n)) begin
            if (!(c <= 4'he)) $error("bounded");
            if (c == 4'd3 && !_cover0) begin
                _cover0 <= 1'b1;
                $display("wire$cover %m 0");
            end
        end
    end
`endif
    assign y = c;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
    /* verilator lint_on SYNCASYNCNET */
endmodule
